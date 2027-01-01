#!/usr/bin/env bash
# Names the audio and subtitle tracks of .mkv files, e.g. to mark a commentary track, so
# PiStream (and VLC, Kodi, Plex…) shows "English · Commentary" instead of just "English".
#
#   tools/label-tracks.sh FILE|FOLDER                       lists the tracks of each file
#   tools/label-tracks.sh [--apply] [-r] [--audio N "NAME"] [--sub N "NAME"] ... FILE|FOLDER [...]
#
# N is the track's number among the audio (or subtitle) tracks, as listed: 1 is the first.
# A name that mentions commentary ("Commentary", "Director's commentary", "Commentaire")
# also sets the track's commentary flag; any other name clears it. An empty name ("")
# removes the name and the flag. --audio and --sub can be given several times.
#
# With a folder, every .mkv in it gets the same change (the episodes of a season, say);
# -r also does the folders inside. Files without track N are skipped.
#
# Without --apply nothing is changed: it lists what it would do. mkvpropedit (package
# mkvtoolnix) only rewrites the track header inside the file: it takes a moment, needs no
# free space, and leaves the video and sound untouched. Afterwards press ⟳ in PiStream
# (or wait for the next scan) so it reads the new names.
#
# Examples:
#   tools/label-tracks.sh "/mnt/media/Films/Ant Man"
#   tools/label-tracks.sh --apply --audio 2 "Commentary" "/mnt/media/Films/Ant Man/Ant Man.mkv"
#   tools/label-tracks.sh --apply --audio 3 "Director's commentary" --sub 2 "Commentary" "/mnt/media/Films/Ant Man"
set -euo pipefail

MKVPROPEDIT="${MKVPROPEDIT:-mkvpropedit}"
FFPROBE="${FFPROBE:-ffprobe}"

usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; exit 1; }

apply=0 recursive=0
# Fields are split on the "unit separator" character: unlike a tab, read keeps empty ones.
SEP=$'\x1f'
edits=()   # "a␟2␟Commentary" / "s␟1␟Forced"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --apply) apply=1; shift ;;
    -r|--recursive) recursive=1; shift ;;
    --audio|--sub)
      [[ $# -ge 3 ]] || { echo "$1 needs a track number and a name" >&2; exit 1; }
      [[ $2 =~ ^[1-9][0-9]*$ ]] || { echo "$1 wants a track number (1 = the first), got: $2" >&2; exit 1; }
      [[ $1 == --audio ]] && kind=a || kind=s
      edits+=("$kind$SEP$2$SEP$3"); shift 3 ;;
    -h|--help) usage ;;
    -*) echo "unknown option: $1" >&2; usage ;;
    *) break ;;
  esac
done
[[ $# -ge 1 ]] || usage
for p in "$@"; do [[ -e $p ]] || { echo "not found: $p" >&2; exit 1; }; done

need=("$FFPROBE")
((${#edits[@]})) && need+=("$MKVPROPEDIT")
for tool in "${need[@]}"; do
  if ! command -v "$tool" >/dev/null; then
    echo "Needs $tool. On the Pi: sudo apt install mkvtoolnix ffmpeg" >&2
    exit 1
  fi
done

# "Director's commentary" (commentary), or (no name).
describe() {
  if [[ -n $1 ]]; then printf '"%s"' "$1"; else printf '(no name)'; fi
  if (($2)); then printf ' (commentary)'; fi
}
mentions_commentary() { [[ ${1,,} == *comment* || ${1,,} == *comentario* || ${1,,} == *kommentar* ]]; }

# One track's details, from ffprobe: lang␟name␟flags␟codec, flags like "default,commentary".
track_info() {  # file kind(a|s) position(0-based)
  local out lang name flags=()
  out=$("$FFPROBE" -v error -select_streams "$2:$3" \
    -show_entries stream=codec_name:stream_tags=language,title:stream_disposition=default,forced,comment,hearing_impaired \
    -of default=nw=1 "$1" 2>/dev/null || true)
  lang=$(grep -m1 -i '^TAG:language=' <<< "$out" | cut -d= -f2- || true)
  name=$(grep -m1 -i '^TAG:title=' <<< "$out" | cut -d= -f2- || true)
  for f in default forced comment hearing_impaired; do
    grep -qx "DISPOSITION:$f=1" <<< "$out" && flags+=("${f/comment/commentary}")
  done
  codec=$(grep -m1 '^codec_name=' <<< "$out" | cut -d= -f2- || true)
  local IFS=,
  printf '%s\n' "${lang:-und}$SEP$name$SEP${flags[*]}$SEP$codec"
}
count() { "$FFPROBE" -v error -select_streams "$2" -show_entries stream=index -of csv=p=0 "$1" 2>/dev/null | grep -c . || true; }

list_file() {
  local f=$1 kind n i info lang name flags codec
  echo "$f"
  for kind in a s; do
    n=$(count "$f" "$kind")
    for ((i = 0; i < n; i++)); do
      IFS=$SEP read -r lang name flags codec < <(track_info "$f" "$kind" "$i")
      printf '  %-11s %-4s %-14s %-28s %s\n' "$([[ $kind == a ]] && echo audio || echo subtitle) $((i + 1))" "$lang" "$codec" \
        "${name:+\"$name\"}" "${flags:+($flags)}"
    done
  done
}

depth=(-maxdepth 1)
((recursive)) && depth=()
files=()
while IFS= read -r -d '' f; do files+=("$f"); done < <(find "$@" "${depth[@]}" -type f -iname '*.mkv' -print0 | sort -z)
((${#files[@]})) || { echo "no .mkv files found" >&2; exit 1; }

if ((${#edits[@]} == 0)); then
  for f in "${files[@]}"; do list_file "$f"; done
  exit 0
fi

changed=0 same=0 skipped=0 failed=0
for f in "${files[@]}"; do
  args=() lines=() missing=
  for e in "${edits[@]}"; do
    IFS=$SEP read -r kind num name <<< "$e"
    what=$([[ $kind == a ]] && echo audio || echo subtitle)
    if (($(count "$f" "$kind") < num)); then
      missing="no $what track $num"
      break
    fi
    IFS=$SEP read -r _ cur_name cur_flags _ < <(track_info "$f" "$kind" "$((num - 1))")
    want_flag=0
    [[ -n $name ]] && mentions_commentary "$name" && want_flag=1
    cur_flag=0
    [[ ,$cur_flags, == *,commentary,* ]] && cur_flag=1
    [[ $cur_name == "$name" && $cur_flag == "$want_flag" ]] && continue
    args+=(--edit "track:$kind$num")
    if [[ -z $name ]]; then args+=(--delete name); else args+=(--set "name=$name"); fi
    args+=(--set "flag-commentary=$want_flag")
    lines+=("$what $num: $(describe "$cur_name" "$cur_flag") -> $(describe "$name" "$want_flag")")
  done
  if [[ -n $missing ]]; then
    echo "$f: skipped, $missing" >&2
    skipped=$((skipped + 1))
    continue
  fi
  if ((${#args[@]} == 0)); then
    same=$((same + 1))
    continue
  fi
  echo "$f"
  printf '  %s\n' "${lines[@]}"
  changed=$((changed + 1))
  ((apply)) || continue
  if ! out=$("$MKVPROPEDIT" "$f" "${args[@]}" 2>&1); then
    echo "  failed: $(grep -m1 -i 'error' <<< "$out" || echo "$out")" >&2
    failed=$((failed + 1))
  fi
done

if ((apply)); then
  echo "changed $((changed - failed)) files, $same already named so, $skipped skipped, $failed failed"
else
  echo "$changed files would change ($same already named so, $skipped skipped)"
  echo "nothing was changed: run again with --apply to do it"
fi
