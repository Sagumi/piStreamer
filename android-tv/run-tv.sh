#!/usr/bin/env bash
# Build the app, start the lightweight TV emulator (resource-capped), install and launch.
# Usage: ./run-tv.sh [--no-build] [--stop]
set -euo pipefail

SDK="${ANDROID_HOME:-$HOME/Android/Sdk}"
# Always name the emulator's serial: a real TV connected over adb must never be the target
# (adb -e is not enough, it also matches devices connected over the network).
SERIAL="emulator-5554"
ADB=("$SDK/platform-tools/adb" -s "$SERIAL")
EMULATOR="$SDK/emulator/emulator"
AVD="TV_Lite"
UNIT="tv-emulator"
PKG="dev.pistream.tv"
DIR="$(cd "$(dirname "$0")" && pwd)"
APK="$DIR/app/build/outputs/apk/debug/app-debug.apk"

if [[ "${1:-}" == "--stop" ]]; then
  systemctl --user stop "$UNIT.scope" 2>/dev/null && echo "Emulator stopped." || echo "Emulator not running."
  exit 0
fi

if [[ "${1:-}" != "--no-build" ]]; then
  echo "==> Building debug APK"
  (cd "$DIR" && ./gradlew assembleDebug)
  # Free the build daemons' memory before the emulator starts.
  (cd "$DIR" && ./gradlew --stop >/dev/null)
fi

if systemctl --user is-active --quiet "$UNIT.scope"; then
  echo "==> Emulator already running"
else
  echo "==> Starting $AVD (max 2.5 GB RAM, 1.5 CPU cores)"
  systemd-run --user --scope -q -p MemoryMax=2500M -p MemorySwapMax=0 -p CPUQuota=150% --unit="$UNIT" \
    nice -n 10 "$EMULATOR" -avd "$AVD" -no-snapshot -no-audio -no-boot-anim >/dev/null 2>&1 &
fi

echo "==> Waiting for boot"
"${ADB[@]}" wait-for-device
"${ADB[@]}" shell 'while [ "$(getprop sys.boot_completed)" != 1 ]; do sleep 2; done'

echo "==> Installing"
"${ADB[@]}" install -r "$APK"

echo "==> Launching"
"${ADB[@]}" shell monkey -p "$PKG" -c android.intent.category.LEANBACK_LAUNCHER 1 >/dev/null 2>&1
echo "Done. Stop the emulator with: $0 --stop"
