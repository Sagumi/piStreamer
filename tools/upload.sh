#!/usr/bin/env bash
# Copies this repository to the Pi without going through git, and without the compiled
# files (anything in .gitignore: target/, Android build folders, config.toml...).
#
#   tools/upload.sh [-n] [--with-tv] USER@HOST:PATH
#
#   e.g. tools/upload.sh pi@192.168.2.70:~/piStreamer/
#
# Only changed files are sent. Files deleted here are deleted there too, except ignored
# ones: the Pi's target/ (so no full rebuild) and its config.toml are left alone, and so
# is its .git folder (git pull still works there).
#   -n          show what would be sent or deleted, change nothing
#   --with-tv   also send android-tv/ (the Pi doesn't need it to build the server)
#
# Then on the Pi: cargo build --release, install the binary and restart the service.
set -euo pipefail

usage() { sed -n '5,7p' "$0" | sed 's/^# \{0,3\}//' >&2; exit 2; }

dry=() tv=(--exclude=/android-tv) dest=""
for a in "$@"; do
  case "$a" in
    -n|--dry-run) dry=(--dry-run) ;;
    --with-tv) tv=() ;;
    -h|--help) usage ;;
    -*) echo "unknown option: $a" >&2; usage ;;
    *) [[ -z "$dest" ]] || usage; dest="$a" ;;
  esac
done
[[ "$dest" == *:* ]] || usage
# The source ends with "/", so its contents go into PATH (with or without a final "/").
command -v rsync >/dev/null || { echo "rsync is not installed here (sudo apt install rsync)" >&2; exit 1; }

repo="$(cd "$(dirname "$0")/.." && pwd)"
# ':- .gitignore' keeps ignored files from being sent. It only shields them from --delete
# where the Pi already has the .gitignore, so protect the top-level ones explicitly too
# (target/, data/, config.toml): a first upload to an empty folder must not wipe them.
protect=(--filter='P /.git/')
while IFS= read -r line || [[ -n "$line" ]]; do
  line="${line%$'\r'}"
  [[ -z "$line" || "$line" == \#* ]] || protect+=(--filter="P $line")
done < "$repo/.gitignore"

rsync -av --delete "${dry[@]}" "${protect[@]}" \
  --filter=':- .gitignore' --exclude=/.git "${tv[@]}" \
  "$repo/" "$dest"
