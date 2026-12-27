#!/bin/sh
# Rebuilds bootloader.bin: ESP-IDF's own bootloader with rollback switched on.
# Run it inside the espressif/idf:v5.5.1 container, or after sourcing that
# version's export.sh. The result is the same every time.
set -e
cd "$(dirname "$0")"
idf.py -B "${1:-/tmp/t962-bootloader}" -D SDKCONFIG="${1:-/tmp/t962-bootloader}/sdkconfig" bootloader
cp "${1:-/tmp/t962-bootloader}/bootloader/bootloader.bin" bootloader.bin
