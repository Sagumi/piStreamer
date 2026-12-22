#!/bin/sh
if [ "$(id -u)" -ne 0 ]; then
    echo "Error: This script must be run as root (try: sudo $0)" >&2
    exit 1
fi

cargo build --release
sudo systemctl stop pistream
sudo install -m 755 target/release/pistream /usr/local/bin/pistream
sudo systemctl start pistream

