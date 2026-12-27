"""Packs the web pages into web/dist, ready for the Wi-Fi board's flash."""
import base64, gzip, pathlib

here = pathlib.Path(__file__).parent
face = "".join(
    "@font-face{font-family:B612;font-weight:%s;font-display:swap;src:url(data:font/woff2;base64,%s)}"
    % (weight, base64.b64encode((here / f"vendor/b612-{name}.woff2").read_bytes()).decode())
    for name, weight in (("Regular", 400), ("Bold", 700))
)
(here / "dist").mkdir(exist_ok=True)
for name in ("index", "docs"):
    page = (here / f"{name}.html").read_text().replace("/*FONTS*/", face).encode()
    (here / f"dist/{name}.html").write_bytes(page)
    (here / f"dist/{name}.html.gz").write_bytes(gzip.compress(page, 9, mtime=0))
