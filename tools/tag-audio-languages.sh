#!/usr/bin/env bash
# Sets the language of the audio tracks in every .mkv file of a folder, so players can
# name the tracks ("French", "English") instead of numbering them, and optionally which
# track plays by default.
#
#   tools/tag-audio-languages.sh [--apply] [--default N] FOLDER [LANG1 LANG2 ...]
#
# The first audio track of each file gets LANG1, the second LANG2, and so on. Use codes
# like fr, en, es, de, it, ja (or fre, eng, spa...). Subfolders (seasons) are included.
# --default N makes audio track N (1 = the first) the default one, and no other; it can
# be used with or without languages.
#
# Without --apply nothing is changed: it lists what it would do. Files whose number of
# audio tracks differs from the number of languages given (or that have fewer than N
# tracks) are skipped, as a different layout means the order may differ too.
#
# mkvpropedit (package mkvtoolnix) only rewrites the track header inside the file: it
# takes a moment per file, needs no free space, and leaves the video and sound untouched.
# Afterwards press ⟳ in PiStream (or restart it) so it reads the new names.
#
# Example, after checking by ear that the first track is French:
#   tools/tag-audio-languages.sh "/mnt/media/media/Videos/TV/Some Show" fr en
#   tools/tag-audio-languages.sh --apply "/mnt/media/media/Videos/TV/Some Show" fr en
# and to start on the English track:
#   tools/tag-audio-languages.sh --apply --default 2 "/mnt/media/media/Videos/TV/Some Show" fr en
set -euo pipefail

MKVPROPEDIT="${MKVPROPEDIT:-mkvpropedit}"
FFPROBE="${FFPROBE:-ffprobe}"

usage() { sed -n '2,25p' "$0" | sed 's/^# \{0,1\}//'; exit 1; }
apply=0 default=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --apply) apply=1; shift ;;
    --default) [[ "${2:-}" =~ ^[1-9][0-9]*$ ]] || usage; default=$2; shift 2 ;;
    *) break ;;
  esac
done
[[ $# -ge 1 && -d "$1" ]] || usage
folder="$1"; shift
langs=("$@")
[[ ${#langs[@]} -gt 0 || $default -gt 0 ]] || usage

for tool in "$MKVPROPEDIT" "$FFPROBE"; do
  if ! command -v "$tool" >/dev/null; then
    echo "Needs $tool. On the Pi: sudo apt install mkvtoolnix ffmpeg" >&2
    exit 1
  fi
done

# Each audio track's language ("-" when untagged), with "*" on the default one:
# e.g. "-* -" or "fre eng*".
current() {
  paste -d ' ' \
    <("$FFPROBE" -v error -select_streams a -show_entries stream_tags=language -of csv=p=0 "$1" |
      awk '{ print ($0 == "" || $0 == "und") ? "-" : $0 }') \
    <("$FFPROBE" -v error -select_streams a -show_entries stream_disposition=default -of csv=p=0 "$1") |
    awk '{ printf "%s%s%s", (NR > 1 ? " " : ""), $1, ($2 == 1 ? "*" : "") } END { print "" }'
}

# What a file looks like afterwards, for the dry run: "fre eng*".
target() {
  local n=$1 out=() i
  for ((i = 1; i <= n; i++)); do
    local cur
    cur=$(cut -d ' ' -f "$i" <<<"$2")
    local lang=${langs[$((i - 1))]:-${cur%\*}}
    local star=""
    if [[ $default -gt 0 ]]; then [[ $i -eq $default ]] && star="*"; else [[ $cur == *\* ]] && star="*"; fi
    out+=("$lang$star")
  done
  echo "${out[*]}"
}

edit_args=()
for i in "${!langs[@]}"; do
  edit_args+=(--edit "track:a$((i + 1))" --set "language=${langs[$i]}")
done

changed=0 skipped=0 same=0 failed=0
while IFS= read -r -d '' f; do
  name="${f#"$folder"/}"
  before="$(current "$f")"
  count=$(wc -w <<<"$before")
  if [[ ${#langs[@]} -gt 0 && "$count" -ne "${#langs[@]}" ]]; then
    echo "skip     $name ($count audio track(s), ${#langs[@]} language(s) given)"
    skipped=$((skipped + 1))
    continue
  fi
  if [[ "$count" -lt "$default" ]]; then
    echo "skip     $name ($count audio track(s), no track $default to make default)"
    skipped=$((skipped + 1))
    continue
  fi
  args=("${edit_args[@]}")
  if [[ $default -gt 0 ]]; then
    for ((i = 1; i <= count; i++)); do
      args+=(--edit "track:a$i" --set "flag-default=$([[ $i -eq $default ]] && echo 1 || echo 0)")
    done
  fi
  if [[ $apply -eq 0 ]]; then
    echo "would    $name: $before -> $(target "$count" "$before")"
    changed=$((changed + 1))
    continue
  fi
  if "$MKVPROPEDIT" --quiet "$f" "${args[@]}"; then
    after="$(current "$f")"
    if [[ "$after" == "$before" ]]; then
      echo "same     $name: $after"
      same=$((same + 1))
    else
      echo "tagged   $name: $before -> $after"
      changed=$((changed + 1))
    fi
  else
    echo "FAILED   $name" >&2
    failed=$((failed + 1))
    # Most likely a mistyped language code, which would fail on every file: stop here.
    echo "Stopped at the first failure; files after it were not touched." >&2
    break
  fi
done < <(find "$folder" -type f -iname '*.mkv' -print0 | sort -z)

if [[ $apply -eq 0 ]]; then
  echo "$changed to tag, $skipped skipped. Nothing changed yet: add --apply to tag them."
else
  echo "$changed tagged, $same already right, $skipped skipped, $failed failed."
  [[ $changed -gt 0 ]] && echo "Press ⟳ in PiStream (or restart it) to pick up the new names."
fi
[[ $failed -eq 0 ]]
