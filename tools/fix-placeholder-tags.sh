#!/usr/bin/env bash
# Replaces the placeholder tags a CD ripper leaves when it couldn't look the disc up
# ("Piste 1", "Track 1", "Album inconnu (2011-11-22 21:13:45)", "Unknown Album",
# "Artiste inconnu"…) with names taken from the files and folders, and sets any tag
# you give it yourself:
#
#   Artist/Album/01 - Song.mp3     title "Song", track 1, album "Album"
#   Artist/Album/CD2/01 Song.mp3   album "Album", disc 2
#
#   tools/fix-placeholder-tags.sh [--apply] [-r] [--force] [TAG OPTIONS] FOLDER|FILE [...]
#
# Only placeholder or missing tags are replaced; real ones are kept, unless --force is
# given (then title, album and track always come from the names). A placeholder artist
# ("Artiste inconnu", "Unknown Artist") is removed, so PiStream uses the Artist folder.
# -r also does the folders inside (each folder is its own album).
# Files: mp3, flac, m4a, ogg, oga, opus, wma, aiff. WAV and .aac files are skipped.
#
# Tag options set a value yourself, on every file given. It replaces what the file has
# and what the names would give. An empty value ("") removes that tag.
#   --album "NAME"         --artist "NAME"       --album-artist "NAME"
#   --year 2011            --genre "NAME"        --disc 2
#   --title "NAME"         --track 3             (these two: one file at a time)
#   --set KEY=VALUE        any other tag, e.g. --set composer="Koji Kondo" (repeatable)
#
# Without --apply nothing is changed: it lists what each file would get. With it, ffmpeg
# copies each file with the new tags and replaces it: the sound is not re-encoded, and
# the other tags and the embedded cover are kept. Afterwards press ⟳ in PiStream (or
# wait for the next scan) so it reads the new tags.
#
# Examples:
#   tools/fix-placeholder-tags.sh "/mnt/media/Musique/Nintendo/The Legend of Zelda 25th Anniversary Special Orchestra"
#   tools/fix-placeholder-tags.sh --apply "/mnt/media/Musique/Nintendo/The Legend of Zelda 25th Anniversary Special Orchestra"
#   tools/fix-placeholder-tags.sh --apply --year 2011 --genre Soundtrack "/mnt/media/Musique/Nintendo/The Legend of Zelda 25th Anniversary Special Orchestra"
#   tools/fix-placeholder-tags.sh --apply --title "Gerudo Valley" "/mnt/media/Musique/Nintendo/The Legend of Zelda 25th Anniversary Special Orchestra/04 - Gerudo Valley.mp3"
set -euo pipefail

FFMPEG="${FFMPEG:-ffmpeg}"
FFPROBE="${FFPROBE:-ffprobe}"

usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; exit 1; }

apply=0 recursive=0 force=0
declare -A manual=()   # tag -> value given on the command line ("" removes the tag)
manual_keys=()
set_manual() { [[ -v "manual[$1]" ]] || manual_keys+=("$1"); manual[$1]=$2; }
need_value() { [[ $# -ge 2 ]] || { echo "$1 needs a value" >&2; exit 1; }; }
while [[ $# -gt 0 ]]; do
  case "$1" in
    --apply) apply=1; shift ;;
    -r|--recursive) recursive=1; shift ;;
    --force) force=1; shift ;;
    --title)        need_value "$@"; set_manual title "$2"; shift 2 ;;
    --album)        need_value "$@"; set_manual album "$2"; shift 2 ;;
    --artist)       need_value "$@"; set_manual artist "$2"; shift 2 ;;
    --album-artist) need_value "$@"; set_manual album_artist "$2"; shift 2 ;;
    --year)         need_value "$@"; set_manual date "$2"; shift 2 ;;
    --genre)        need_value "$@"; set_manual genre "$2"; shift 2 ;;
    --track)        need_value "$@"; set_manual track "$2"; shift 2 ;;
    --disc)         need_value "$@"; set_manual disc "$2"; shift 2 ;;
    --set)
      need_value "$@"
      [[ $2 =~ ^([A-Za-z0-9_]+)=(.*)$ ]] || { echo "--set wants KEY=VALUE, got: $2" >&2; exit 1; }
      set_manual "${BASH_REMATCH[1],,}" "${BASH_REMATCH[2]}"; shift 2 ;;
    -h|--help) usage ;;
    -*) echo "unknown option: $1" >&2; usage ;;
    *) break ;;
  esac
done
[[ $# -ge 1 ]] || usage
for p in "$@"; do [[ -e $p ]] || { echo "not found: $p" >&2; exit 1; }; done
for k in track disc; do
  if [[ -v "manual[$k]" && -n ${manual[$k]} && ! ${manual[$k]} =~ ^[0-9]+(/[0-9]+)?$ ]]; then
    echo "--$k wants a number (or N/TOTAL), got: ${manual[$k]}" >&2; exit 1
  fi
done

# Placeholders (matched in lower case) written by Windows Media Player, iTunes, EAC and
# others, in several languages.
is_placeholder_title()  { [[ -z $1 || ${1,,} =~ ^(piste|track|titre|pista|spur|faixa|traccia)[[:space:]]*[0-9]+$ ]]; }
is_placeholder_album()  { [[ -z $1 || ${1,,} =~ ^(album[[:space:]]+inconnu|unknown[[:space:]]+album|álbum[[:space:]]+desconocido|unbekanntes[[:space:]]+album|album[[:space:]]+sconosciuto)([[:space:]]*\(.*\))?$ ]]; }
is_placeholder_artist() { [[ ${1,,} =~ ^(artiste[[:space:]]+inconnu|unknown[[:space:]]+artist|artista[[:space:]]+desconocido|unbekannter[[:space:]]+interpret|artista[[:space:]]+sconosciuto)$ ]]; }
# A disc folder: CD1, CD 2, Disc 1, Disk2, Part 1.
disc_dir_re='^(cd|dis[ck]|part)[[:space:]._-]*([0-9]{1,2})$'

# One tag from ffprobe's output (file level, or stream level for Ogg/Opus).
tag_of() { grep -m1 -i "^TAG:$1=" <<< "$2" | cut -d= -f2- || true; }
# A track or disc "3/12" already is 3, unless a total is wanted too.
comparable() { if [[ ($1 == track || $1 == disc) && $3 != */* ]]; then echo "${2%%/*}"; else echo "$2"; fi; }

depth=(-maxdepth 1)
((recursive)) && depth=()
files=()
while IFS= read -r -d '' f; do files+=("$f"); done < <(find "$@" "${depth[@]}" -type f \( -iname '*.mp3' \
  -o -iname '*.flac' -o -iname '*.m4a' -o -iname '*.aac' -o -iname '*.ogg' -o -iname '*.oga' -o -iname '*.opus' \
  -o -iname '*.wma' -o -iname '*.wav' -o -iname '*.aiff' \) ! -name '.fix-tags-*' ! -name '.album-artist-*' -print0 | sort -z)
if ((${#files[@]} > 1)); then
  for k in title track; do
    if [[ -v "manual[$k]" ]]; then
      echo "--$k is for one file at a time, but ${#files[@]} files were found" >&2; exit 1
    fi
  done
fi

changed=0 same=0 failed=0 skipped=0
for f in "${files[@]}"; do
  name=${f##*/}
  ext=${name##*.}
  if [[ ${ext,,} == wav || ${ext,,} == aac ]]; then
    echo "${f}: skipped, .${ext,,} files can't hold these tags" >&2
    skipped=$((skipped + 1))
    continue
  fi
  tags=$("$FFPROBE" -v error -show_entries format_tags:stream_tags -of default=nw=1 "$f" 2>/dev/null || true)
  cur_title=$(tag_of title "$tags")
  cur_album=$(tag_of album "$tags")
  cur_track=$(tag_of track "$tags")
  cur_disc=$(tag_of disc "$tags")
  cur_artist=$(tag_of artist "$tags")
  cur_album_artist=$(tag_of album_artist "$tags")

  # From the names: "01 - Song", "01 Song", "1-01 Song" (disc 1, track 1), "01. Song".
  stem=${name%.*}
  new_title=$stem new_track=
  if [[ $stem =~ ^([0-9]{1,2}[-.])?([0-9]{1,3})[[:space:]._-]+(.+)$ ]]; then
    new_track=$((10#${BASH_REMATCH[2]}))
    new_title=${BASH_REMATCH[3]}
  fi
  dir=$(cd "$(dirname -- "$f")" && pwd)
  new_album=${dir##*/} new_disc=
  if [[ ${new_album,,} =~ $disc_dir_re ]]; then
    new_disc=$((10#${BASH_REMATCH[2]}))
    new_album=$(basename -- "$(dirname -- "$dir")")
  fi

  # What each tag should become: from the names, then what was given on the command line.
  declare -A want=()
  keys=()
  wish() { [[ -v "want[$1]" ]] || keys+=("$1"); want[$1]=$2; }
  if ((force)) || is_placeholder_title "$cur_title"; then wish title "$new_title"; fi
  if ((force)) || is_placeholder_album "$cur_album"; then wish album "$new_album"; fi
  if [[ -n $new_track ]] && { ((force)) || [[ -z $cur_track ]]; }; then wish track "$new_track"; fi
  if [[ -n $new_disc && -z $cur_disc ]]; then wish disc "$new_disc"; fi
  if is_placeholder_artist "$cur_artist"; then wish artist ""; fi
  if is_placeholder_artist "$cur_album_artist"; then wish album_artist ""; fi
  for k in "${manual_keys[@]}"; do wish "$k" "${manual[$k]}"; done

  args=() changes=()
  for k in "${keys[@]}"; do
    v=${want[$k]}
    cur=$(tag_of "$k" "$tags")
    [[ $(comparable "$k" "$cur" "$v") == "$v" ]] && continue
    args+=(-metadata "$k=$v")
    if [[ -z $v ]]; then
      changes+=("${k//_/ }: $cur -> (removed)")
    else
      changes+=("${k//_/ }: ${cur:-(none)} -> $v")
    fi
  done
  unset want

  if ((${#args[@]} == 0)); then
    same=$((same + 1))
    continue
  fi
  echo "$f"
  printf '  %s\n' "${changes[@]}"
  changed=$((changed + 1))
  ((apply)) || continue

  tmp="${f%/*}/.fix-tags-$$.$ext"
  extra=()
  case ${ext,,} in
    mp3) extra=(-id3v2_version 3) ;;   # ID3v2.3: read by every player (Windows too)
    aiff) extra=(-write_id3v2 1) ;;    # AIFF only keeps tags in an ID3 block
  esac
  # Ogg and Opus keep their tags on the audio stream: set them there too.
  if [[ ${ext,,} == ogg || ${ext,,} == oga || ${ext,,} == opus ]]; then
    for ((i = 0; i < ${#args[@]}; i += 2)); do extra+=(-metadata:s:a:0 "${args[i+1]}"); done
  fi
  written=
  # -map 0: every stream, the cover picture included; the other tags are copied by default.
  if "$FFMPEG" -v error -nostdin -y -i "$f" -map 0 -c copy "${extra[@]}" "${args[@]}" "$tmp" && [[ -s $tmp ]]; then
    written=$("$FFPROBE" -v error -show_entries format_tags:stream_tags -of default=nw=1 "$tmp" 2>/dev/null || true)
  fi
  # Only replace the file when the new one really has every tag asked for.
  ok=0
  if [[ -n $written ]]; then
    ok=1
    for ((i = 0; i < ${#args[@]}; i += 2)); do
      kv=${args[i+1]}
      k=${kv%%=*} v=${kv#*=}
      got=$(tag_of "$k" "$written")
      if [[ $(comparable "$k" "$got" "$v") != "$v" ]]; then
        echo "  ${k//_/ } didn't stick (the file has: ${got:-(none)})" >&2
        ok=0
      fi
    done
  fi
  if ((ok)); then
    mv -f -- "$tmp" "$f"
  else
    rm -f -- "$tmp"
    echo "  failed: left unchanged" >&2
    failed=$((failed + 1))
  fi
done

if ((apply)); then
  echo "fixed $((changed - failed)) files, $same already fine, $failed failed, $skipped WAV/AAC skipped"
else
  echo "$changed files would change ($same already fine, $skipped WAV/AAC skipped)"
  echo "nothing was changed: run again with --apply to do it"
fi
