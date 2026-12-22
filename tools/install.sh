#!/bin/sh

cargo build --release
ls -lh target/release/pistream        # should be several MB
sudo systemctl stop pistream
sudo install -m 755 target/release/pistream /usr/local/bin/pistream
sudo systemctl start pistream
systemctl status pistream
