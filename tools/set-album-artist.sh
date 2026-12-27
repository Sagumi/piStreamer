#!/usr/bin/env bash
# Sets the "album artist" tag of every music file in a folder, so PiStream groups the
# tracks as one album even when each has its own artist (compilations, soundtracks,
# "feat." tracks).
#
#   tools/set-album-artist.sh [--apply] [-r] "ALBUM ARTIST" FOLDER [FOLDER...]
#
# -r also does the folders inside (e.g. a "Compilations" folder holding many albums).
# Files: mp3, flac, m4a, ogg, oga, opus, wma, aiff, alac. WAV and raw .aac files are
# listed but left alone: WAV tags have no album artist field and .aac files have no
# tags at all. Keep such an album in its own Artist/Album folder instead (or convert a
# WAV album to FLAC, which is lossless, and .aac files to .m4a with -c copy).
#
# Without --apply nothing is changed: it lists each file with its current album artist.
# With it, ffmpeg copies each file with the new tag and replaces it: the sound is not
# re-encoded, and the other tags and the embedded cover are kept. Files that already
# have that album artist are skipped. Afterwards press ⟳ in PiStream (or wait for the
# next scan) so it reads the new tags.
#
# Example:
#   tools/set-album-artist.sh "Various Artists" "/mnt/media/Music/Now 42"
#   tools/set-album-artist.sh --apply "Various Artists" "/mnt/media/Music/Now 42"
set -euo pipefail

FFMPEG="${FFMPEG:-ffmpeg}"
FFPROBE="${FFPROBE:-ffprobe}"

usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d'  | sed 's/^# \{0,1\}//'; exit 1; }
apply=0 recursive=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --apply) apply=1; shift ;;
    -r|--recursive) recursive=1; shift ;;
    -h|--help) usage ;;
    -*) echo "unknown option: $1" >&2; usage ;;
    *) break ;;
  esac
done
[[ $# -ge 2 && -n "$1" ]] || usage
artist=$1; shift
for dir in "$@"; do [[ -d $dir ]] || { echo "not a folder: $dir" >&2; exit 1; }; done

depth=(-maxdepth 1)
((recursive)) && depth=()
changed=0 same=0 failed=0 skipped=0
while IFS= read -r -d '' f; do
  # Ogg and Opus keep their tags on the audio stream, the others on the file.
  current=$("$FFPROBE" -v error -show_entries format_tags=album_artist:stream_tags=album_artist \
    -of default=nw=1:nk=1 "$f" 2>/dev/null | grep -m1 . || true)
  if [[ $current == "$artist" ]]; then
    same=$((same + 1))
    continue
  fi
  name=${f##*/}
  ext=${name##*.}
  if [[ ${ext,,} == wav || ${ext,,} == aac ]]; then
    echo "${f}: skipped, .${ext,,} files can't hold an album artist tag" >&2
    skipped=$((skipped + 1))
    continue
  fi
  echo "${f}: ${current:-(none)} -> $artist"
  changed=$((changed + 1))
  ((apply)) || continue
  tmp="${f%/*}/.album-artist-$$.$ext"
  # -map 0: every stream, the cover picture included; the tags are copied by default.
  extra=()
  case ${ext,,} in
    mp3) extra=(-id3v2_version 3) ;;   # ID3v2.3: read by every player (Windows too)
    aiff) extra=(-write_id3v2 1) ;;    # AIFF only keeps tags in an ID3 block
  esac
  written=
  if "$FFMPEG" -v error -nostdin -y -i "$f" -map 0 -c copy "${extra[@]}" -metadata album_artist="$artist" "$tmp" && [[ -s $tmp ]]; then
    written=$("$FFPROBE" -v error -show_entries format_tags=album_artist:stream_tags=album_artist -of default=nw=1:nk=1 "$tmp" 2>/dev/null || true)
  fi
  # Only replace the file when the new one really has the tag.
  if grep -qxF -- "$artist" <<< "$written"; then
    mv -f -- "$tmp" "$f"
  else
    rm -f -- "$tmp"
    echo "  failed: the tag didn't stick, left unchanged" >&2
    failed=$((failed + 1))
  fi
done < <(find "$@" "${depth[@]}" -type f \( -iname '*.mp3' -o -iname '*.flac' -o -iname '*.m4a' -o -iname '*.aac' \
  -o -iname '*.ogg' -o -iname '*.oga' -o -iname '*.opus' -o -iname '*.wma' -o -iname '*.wav' -o -iname '*.aiff' \
  -o -iname '*.alac' \) ! -name '.album-artist-*' -print0 | sort -z)

if ((apply)); then
  echo "set on $((changed - failed)) files, $same already had it, $failed failed, $skipped WAV/AAC skipped"
else
  echo "$changed files would change ($same already have it, $skipped WAV/AAC skipped)"
  echo "nothing was changed: run again with --apply to do it"
fi
