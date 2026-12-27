"""Makes releases.

    python3 tools/release.py bump 0.2.0    # sets the version everywhere, commits and tags
    python3 tools/release.py pack v0.2.0   # on GitHub, puts the built files and their signature in dist/

After `bump`, push the commit and the tag. GitHub builds, tests, signs and
publishes the rest, and ovens find it within a day.
"""
import glob, hashlib, json, os, re, shutil, subprocess, sys, tempfile, zipfile

ROOT = os.path.realpath(os.path.join(os.path.dirname(__file__), ".."))
os.chdir(ROOT)
CRATES = sorted(glob.glob("crates/*/Cargo.toml")) + ["firmware/Cargo.toml", "oven/Cargo.toml"]
VERSION = re.compile(r'^version = "(\d+\.\d+\.\d+)"$', re.M)


def run(*command, **more):
    return subprocess.run(command, check=True, **more)


def put(path, data):
    open(path, "wb" if isinstance(data, bytes) else "w").write(data)


def bump(new):
    if not re.fullmatch(r"\d{1,2}\.\d{1,2}\.\d{1,2}", new):
        sys.exit("A version is three numbers, such as 0.2.0")
    if run("git", "status", "--porcelain", capture_output=True).stdout:
        sys.exit("Commit your changes first")
    names = []
    for path in CRATES:
        text = open(path).read()
        names.append(re.search(r'^name = "(.+)"$', text, re.M)[1])
        put(path, VERSION.sub(f'version = "{new}"', text, count=1))
    for path in ["Cargo.lock", "firmware/Cargo.lock", "oven/Cargo.lock"]:
        ours = rf'(name = "(?:{"|".join(names)})"\nversion = )"[^"]+"'
        put(path, re.sub(ours, rf'\1"{new}"', open(path).read()))
    run("python3", "crates/t962-portal/openapi.py")
    run("sh", "crates/t962-sim/build.sh")
    run("python3", "tools/oven.py", "build")
    run("cargo", "test", "--quiet", "--locked")
    run("git", "commit", "--quiet", "--all", "-m", f"Release {new}")
    run("git", "tag", "-a", f"v{new}", "-m", f"Release {new}")
    print(f"Tagged v{new}. To publish it:\n\n    git push origin HEAD v{new}\n")


def sign(text):
    """Signs with the key in RELEASE_KEY and checks it against the one ovens know."""
    with tempfile.TemporaryDirectory() as d:
        os.chmod(d, 0o700)
        put(f"{d}/key", os.environ["RELEASE_KEY"])
        put(f"{d}/text", text)
        run("openssl", "pkeyutl", "-sign", "-rawin", "-inkey", f"{d}/key", "-in", f"{d}/text", "-out", f"{d}/sig")
        public = run("openssl", "pkey", "-in", f"{d}/key", "-pubout", "-outform", "DER", capture_output=True).stdout
        if public[-32:] != open("crates/t962-portal/release.pub", "rb").read():
            sys.exit("RELEASE_KEY isn't the key that ovens check for")
        return open(f"{d}/sig", "rb").read()


def pack(tag):
    wrong = [p for p in CRATES if VERSION.search(open(p).read())[1] != tag.removeprefix("v")]
    if wrong:
        sys.exit(f"{tag} doesn't match the version in {', '.join(wrong)}")
    os.makedirs("dist", exist_ok=True)
    files = {}
    for chip, source, name in [
        ("board", "built/board.bin", "t962-wifi-board.bin"),
        ("oven", "built/oven.t962", "t962-oven.t962"),
    ]:
        shutil.copy(source, f"dist/{name}")
        data = open(source, "rb").read()
        files[chip] = {"name": name, "size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
    version = [int(n) for n in tag.removeprefix("v").split(".")]
    text = json.dumps({"version": version, **files}, separators=(",", ":")).encode()
    put("dist/update.txt", sign(text).hex().encode() + b"\n" + text)
    shutil.copy("built/board-install.bin", "dist/t962-wifi-board-install.bin")
    with zipfile.ZipFile("dist/t962-oven-install.zip", "w", zipfile.ZIP_DEFLATED) as z:
        z.write("tools/oven.py", "oven.py")
        z.write("built/oven-flash.img", "oven-flash.img")
        z.write("built/loader.bin", "loader.bin")
        z.write("LICENSE", "LICENSE")
    print(*sorted(os.listdir("dist")), sep="\n")


if len(sys.argv) != 3 or sys.argv[1] not in ("bump", "pack"):
    sys.exit(__doc__)
{"bump": bump, "pack": pack}[sys.argv[1]](sys.argv[2])
