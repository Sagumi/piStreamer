#!/usr/bin/env bash
# Renames video files to "Show S01E02 - Title.ext", from these patterns:
#   "Show Season 01 Episode 02 - Title.ext"
#   "Show [1x02] Title.ext"        (brackets optional, "Show 1x02 - Title.ext" works too)
#   "Show - S1 E 02 - Title.ext"   (any spacing, e.g. "Show S1E2 Title.ext")
#   "Show - 02 - Title.ext"        (no season in the name, as anime releases often are:
#                                   the season is --season N, else from a "Season N"
#                                   folder, else 1)
#   "01 Show Title.ext", "01 & 02 Show Title.ext"   (episode number first; only when the
#                                   name goes on with the show's name: --show NAME, else
#                                   the folder's name, or its parent's for a "Season N"
#                                   folder; spacing and punctuation may differ)
# Underscores used as spaces become spaces; a leading "[Group]" and trailing tags such as
# "[720p]", "[v2]" or "[C75C0142]" are dropped, and so is --drop TEXT at the end of a
# title (any case; repeat it for several). Only video files are touched.
# Shows what it would do; add --apply to rename. Never overwrites an existing file.
#
#   tools/rename-episodes.sh [--apply] [--season N] [--show NAME] [--drop TEXT]... [DIR...]
#   (default folder: the current one)
set -euo pipefail

apply=0
season_opt=
show_opt=
drops=()
while [[ $# -gt 0 ]]; do
  case $1 in
    --apply) apply=1; shift ;;
    --season) season_opt=${2:?--season needs a number}; shift 2 ;;
    --season=*) season_opt=${1#*=}; shift ;;
    --show) show_opt=${2:?--show needs a name}; shift 2 ;;
    --show=*) show_opt=${1#*=}; shift ;;
    --drop) drops+=("${2:?--drop needs a text}"); shift 2 ;;
    --drop=*) drops+=("${1#*=}"); shift ;;
    -h|--help) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
    -*) echo "unknown option: $1 (see --help)" >&2; exit 1 ;;
    *) break ;;
  esac
done
[[ -z $season_opt || $season_opt =~ ^[0-9]+$ ]] || { echo "--season: not a number: $season_opt" >&2; exit 1; }
[[ $# -gt 0 ]] || set -- .

video_exts=' mp4 m4v mkv webm avi mov wmv flv mpg mpeg ts m2ts ogv '
# Matched against the name without its extension, after the clean-up above.
# Groups: 1 show, 2 season, 3 episode, 4 what follows (title).
patterns=(
  '^(.*[^ ]) +[Ss]eason +0*([0-9]+) +[Ee]pisode +0*([0-9]+)(.*)$'
  '^(.*[^ ]) +\[?0*([0-9]+)[xX]0*([0-9]+)\]?(.*)$'
  '^(.*[^ ]) +[Ss] *0*([0-9]+) *[Ee] *0*([0-9]+)(.*)$'
)
# No season: 1 show, 2 episode, 3 what follows.
absolute='^(.*[^ ]) +- +0*([0-9]+)( +-.*)?$'
# Episode number(s) first: 1 episode, 4 second episode, 5 the rest (show, then title).
number_first='^0*([0-9]+)( *(&|\+|-|and) *0*([0-9]+))? *([^0-9].*)$'

lead_tag='^ *\[[^]]*\] *(.*)$'
trail_tag='^(.*[^ ]) *[[(]([^])]*)[])] *$'

# Lowercase letters and digits only, for comparing show names.
squash() { local s=${1,,}; printf '%s' "${s//[^[:alnum:]]/}"; }

# If $1 starts with the show $2 (compared squashed), prints what follows; else fails.
after_show() {
  local text=$1 want i c got=
  want=$(squash "$2")
  [[ -n $want ]] || return 1
  for ((i = 0; i < ${#text}; i++)); do
    [[ $got == "$want" ]] && break
    c=${text:i:1}
    [[ $c == [[:alnum:]] ]] && got+=${c,,}
    [[ $want == "$got"* ]] || return 1
  done
  [[ $got == "$want" ]] || return 1
  printf '%s' "${text:i}"
}

# Whether a trailing "[...]" or "(...)" holds only release details ("720p", "v2", a CRC
# such as "C75C0142", "BluRay x264 AAC"), not part of the title ("[Part 1 & 2]").
is_release_tag() {
  local w words
  read -ra words <<< "${1//[,._-]/ }"
  [[ ${#words[@]} -gt 0 ]] || return 1
  for w in "${words[@]}"; do
    w=${w,,}
    [[ $w =~ ^([0-9]{3,4}[pi]|4k|uhd|hdr|sdr|v[0-9]+|[0-9a-f]{8}|[xh]26[45]|hevc|avc|xvid|divx|10bit|8bit|hi10p?|aac|ac3|eac3|dts|flac|mp3|opus|ddp?[0-9]*|[0-9]ch|bd|bluray|bdrip|brrip|dvd|dvdrip|web|webrip|webdl|dl|hdtv|tv|remux|dual|audio|multi|subs?|subbed|dubbed|eng|jap|jpn)$ ]] || return 1
  done
}

trim() { # leading and trailing spaces and dashes
  local s=$1
  s=${s#"${s%%[! -]*}"}
  s=${s%"${s##*[! -]}"}
  printf '%s' "$s"
}

count=0
for dir in "$@"; do
  dir_season=1
  folder=$(basename -- "$(cd -- "$dir" && pwd)")
  folder_show=$folder
  if [[ $folder =~ ^[Ss](eason)?[\ _.]*0*([0-9]+)$ ]]; then
    dir_season=$((10#${BASH_REMATCH[2]}))
    folder_show=$(basename -- "$(cd -- "$dir/.." && pwd)")
  fi
  known_show=${show_opt:-$folder_show}
  for path in "$dir"/*; do
    [[ -f $path ]] || continue
    name=${path##*/}
    [[ $name == *.* ]] || continue
    ext=${name##*.}
    [[ $video_exts == *" ${ext,,} "* ]] || continue
    stem=${name%.*}

    # Clean-up: underscores as spaces, "[Group]" in front, tags at the end.
    [[ $stem == *_* && $stem != *' '* ]] && stem=${stem//_/ }
    while [[ $stem =~ $lead_tag ]]; do stem=${BASH_REMATCH[1]}; done
    while [[ $stem =~ $trail_tag ]]; do
      before=${BASH_REMATCH[1]} tag=${BASH_REMATCH[2]}
      is_release_tag "$tag" || break
      stem=$before
    done

    show= season= episode= episode2= rest=
    for re in "${patterns[@]}"; do
      if [[ $stem =~ $re ]]; then
        show=${BASH_REMATCH[1]} season=${BASH_REMATCH[2]} episode=${BASH_REMATCH[3]} rest=${BASH_REMATCH[4]}
        break
      fi
    done
    if [[ -z $show && $stem =~ $absolute ]]; then
      show=${BASH_REMATCH[1]} season=${season_opt:-$dir_season} episode=${BASH_REMATCH[2]} rest=${BASH_REMATCH[3]:-}
    fi
    if [[ -z $show && $stem =~ $number_first ]]; then
      episode=${BASH_REMATCH[1]} episode2=${BASH_REMATCH[4]} tail=${BASH_REMATCH[5]}
      if rest=$(after_show "$tail" "$known_show"); then
        show=${tail:0:${#tail}-${#rest}} season=${season_opt:-$dir_season}
      fi
    fi
    [[ -n $show ]] || continue
    # A double episode written "S01E01-E02" or "S01E01E02".
    if [[ -z $episode2 && $rest =~ ^-?[Ee]0*([0-9]+)(.*)$ ]]; then episode2=${BASH_REMATCH[1]} rest=${BASH_REMATCH[2]}; fi

    rest=$(trim "$rest")
    for d in "${drops[@]}"; do
      lower=${rest,,}
      if [[ $lower == *"${d,,}" ]]; then rest=$(trim "${rest:0:${#rest}-${#d}}"); fi
    done

    show=$(trim "$show")
    new=$(printf '%s S%02dE%02d' "$show" "$((10#$season))" "$((10#$episode))")
    [[ -n $episode2 ]] && new+=$(printf -- '-E%02d' "$((10#$episode2))")
    [[ -n $rest ]] && new+=" - $rest"
    new+=".$ext"
    [[ $new == "$name" ]] && continue          # already named that way
    if [[ -e $dir/$new ]]; then
      echo "skip (exists): $name -> $new" >&2
      continue
    fi
    echo "$name -> $new"
    ((apply)) && mv -n -- "$path" "$dir/$new"
    count=$((count + 1))
  done
done
((apply)) && echo "renamed $count files" || echo "$count files would be renamed; run again with --apply to do it"
