#!/usr/bin/env bash
# Run on the Raspberry Pi as root, from the folder holding the pistream binary:
#   sudo ./install.sh ./pistream
set -euo pipefail
BIN="${1:-./pistream}"
HERE="$(cd "$(dirname "$0")" && pwd)"

apt-get update && apt-get install -y ffmpeg
id pistream &>/dev/null || useradd --system --home /var/lib/pistream --shell /usr/sbin/nologin pistream
install -d -o pistream -g pistream /var/lib/pistream
install -m 755 "$BIN" /usr/local/bin/pistream
install -d /etc/pistream
if [ ! -f /etc/pistream/config.toml ]; then
  sed 's|^data_dir = .*|data_dir = "/var/lib/pistream"|' "$HERE/../config.example.toml" > /etc/pistream/config.toml
  echo "Created /etc/pistream/config.toml: edit the [[library]] paths."
fi
install -m 644 "$HERE/pistream.service" /etc/systemd/system/pistream.service
systemctl daemon-reload
systemctl enable --now pistream
echo "PiStream running: http://$(hostname -I | awk '{print $1}'):8096"
