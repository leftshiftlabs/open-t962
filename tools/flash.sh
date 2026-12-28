#!/bin/sh
# Builds the Wi-Fi board's firmware and installs it over USB. Keeps what it has stored.
set -e
cd "$(dirname "$0")/../firmware"
# The board carries the oven's bootloader, to repair it with.
python3 ../tools/oven.py build
cargo build --release
espflash flash --chip esp32s3 --bootloader bootloader/bootloader.bin --erase-parts otadata "$@" target/xtensa-esp32s3-none-elf/release/open-t962
