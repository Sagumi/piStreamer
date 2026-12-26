#!/usr/bin/env bash
# Renames episodes to "Show S01ENN - Title.ext" ("Show S01ENN-ENN - Title.ext" for a double one),
# from these names:
#   "NN Show Title Junk.ext", "NN & NN Show Title Junk.ext"   (the show is --show NAME)
#   "NN Title (1080p HD).ext"                                (no show in the name: --show NAME
#                                                             if given, else the folder's name)
#   "Show Ep NN.ext", "Show Episode NN - Title.ext"          (the show is taken from the name)
#   "abbr_S01E02.ext", "abbr.S01E02.Title.ext"               (season from the name; the show is
#                                                             --show NAME if given, else the
#                                                             name's start, "_" and "." as spaces)
#   "[Group] Show - NN [720p]_HD.ext", "Show - NN (720p, Subbed).ext"
#                                                            (the show is --show NAME if given,
#                                                             else the name's; a leading [Group]
#                                                             and trailing tags are dropped)
#   "Episode 01.ext", "Ep 3 - Title.ext"                     (the show is --show NAME, else the
#                                                             folder's name, or its parent's for
#                                                             a "Season N" folder)
# Release tags at the end of a title ("(1080p HD)", "[720p]", a cut-off "(10") are dropped,
# and "_s " becomes "'s " ("Butterfly Effect_s Divergence").
# Subtitles keep their language part: "Episode 6.en.srt" -> "Show S01E06.en.srt".
# The season is --season N, else from a "Season N" folder, else 1 (or the one in the name).
#
#   tools/rename-numbered-episodes.sh [--apply] [--season N] [--show NAME] [--drop TEXT] [DIR]
#
# Defaults fit "03 Avatar - The Last Airbender The Southern Air Temple Salman SK Silver RG.mp4":
# show "Avatar - The Last Airbender", drop "Salman SK Silver RG" (any case).
# DIR defaults to the current folder. Without --apply it only shows what it would do.
# It never overwrites a file.
set -euo pipefail

apply=0 season= show="Avatar - The Last Airbender" drop="Salman SK Silver RG" show_given=0
while [[ $# -gt 0 ]]; do
  case $1 in
    --apply) apply=1; shift ;;
    --season) season=${2:?}; shift 2 ;;
    --show) show=${2:?}; show_given=1; shift 2 ;;
    --drop) drop=${2:?}; shift 2 ;;
    -h|--help) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
    -*) echo "unknown option: $1 (see --help)" >&2; exit 1 ;;
    *) break ;;
  esac
done
[[ -z $season || $season =~ ^[0-9]+$ ]] || { echo "--season: not a number: $season" >&2; exit 1; }
dir=${1:-.}

# The folder: "Season 2" gives the season, and the show is the folder above it.
folder=$(basename -- "$(cd -- "$dir" && pwd)")
folder_show=$folder
if [[ $folder =~ ^([Ss]eason|[Ss])[\ _.]*0*([0-9]+)$ ]]; then
  [[ -n $season ]] || season=${BASH_REMATCH[2]}
  folder_show=$(basename -- "$(cd -- "$dir/.." && pwd)")
fi
season=${season:-1}

# Number first: 1 episode, 3 second episode, 4 the show's name and the title.
number_first='^0*([0-9]+)( *& *0*([0-9]+))? *(.*)$'
# "Ep NN": 1 show, 3 episode, 4 the title.
ep_word='^(.*[^ ]) +[Ee][Pp]([Ii][Ss][Oo][Dd][Ee])?\.? *0*([0-9]+)(.*)$'
# "S01E02" already there: 1 show, 2 season, 3 episode, 4 the title.
sxxexx='^(.*[^ _.-])[ _.-]+[Ss]0*([0-9]+)[Ee]0*([0-9]+)(.*)$'
# "Show - NN" (after the tags are dropped): 1 show, 2 episode, 4 the title.
dash_number='^(.*[^ ]) +- +0*([0-9]+)( +- +(.*))?$'
lead_group='^ *\[[^]]*\][ _]*(.*)$'
trail_tag='^(.*[^ _])[ _]*(\[[^]]*\]|\([^)]*\))$'
trail_word='^(.*[^ _])[ _]+(HD|SD|FHD|UHD)$'
# A tag at the end of a title, and what makes it a release tag rather than part of the title.
end_tag='^(.*[^ _])[ _]*[[(]([^])]*)[])]$'
release_word='(^|[ ,_])([0-9]{3,4}[pi]|hd|fhd|uhd|subbed|dubbed|x26[45]|h26[45]|hevc|[0-9a-f]{8})([ ,_]|$)'
cut_off='^(.*[^ _])[ _]*[[(][^])]*$'
# Only an episode number: 1 episode, 3 the title.
ep_only='^[Ee][Pp]([Ii][Ss][Oo][Dd][Ee])?\.? *0*([0-9]+)(.*)$'
# One piece of a subtitle's language part, taken off the end: ".en", ".pt-BR", ".sdh", ".forced".
sub_tag='^(.+)\.([a-z]{2,3}(-[A-Za-z]{2})?|sdh|SDH|forced|cc|CC|hi)$'
count=0
for path in "$dir"/*; do
  [[ -f $path ]] || continue
  name=${path##*/}
  ext=${name##*.}
  stem=${name%.*}
  case ${ext,,} in
    srt|ass|ssa|sub|vtt|idx|sup)
      while [[ $stem =~ $sub_tag ]]; do stem=${BASH_REMATCH[1]} ext=${BASH_REMATCH[2]}.$ext; done ;;
  esac
  file_season=$season
  # For "Show - NN": without "[Group]" in front and tags at the end.
  bare=$stem
  while [[ $bare =~ $lead_group ]]; do bare=${BASH_REMATCH[1]}; done
  while [[ $bare =~ $trail_tag || $bare =~ $trail_word ]]; do bare=${BASH_REMATCH[1]}; done
  if [[ $stem =~ $sxxexx ]]; then
    file_show=${BASH_REMATCH[1]} file_season=${BASH_REMATCH[2]} ep=${BASH_REMATCH[3]} ep2= title=${BASH_REMATCH[4]}
    if [[ $stem != *' '* ]]; then file_show=${file_show//[_.]/ } title=${title//[_.]/ }; fi
    ((show_given)) && file_show=$show
    # A double episode it already named "S01E01-E02".
    if [[ $title =~ ^-?[Ee]0*([0-9]+)(.*)$ ]]; then ep2=${BASH_REMATCH[1]} title=${BASH_REMATCH[2]}; fi
  elif [[ $bare =~ $dash_number ]]; then
    file_show=${BASH_REMATCH[1]} ep=${BASH_REMATCH[2]} ep2= title=${BASH_REMATCH[4]}
    ((show_given)) && file_show=$show
  elif [[ $stem =~ $ep_only ]]; then
    ep=${BASH_REMATCH[2]} ep2= title=${BASH_REMATCH[3]}
    if ((show_given)); then file_show=$show; else file_show=$folder_show; fi
  elif [[ $stem =~ $ep_word ]]; then
    file_show=${BASH_REMATCH[1]} ep=${BASH_REMATCH[3]} ep2= title=${BASH_REMATCH[4]}
  elif [[ $stem =~ $number_first ]]; then
    ep=${BASH_REMATCH[1]} ep2=${BASH_REMATCH[3]} rest=${BASH_REMATCH[4]}
    if [[ ${rest,,} == "${show,,}"* ]]; then
      file_show=$show title=${rest:${#show}}
    else # no show in the name: the rest is the title
      if ((show_given)); then file_show=$show; else file_show=$folder_show; fi
      title=$rest
    fi
  else
    continue
  fi
  [[ ${title,,} == *"${drop,,}" ]] && title=${title:0:${#title}-${#drop}}
  title=$(sed 's/^[ -]*//; s/[ -]*$//' <<< "$title")
  [[ $title =~ $cut_off ]] && title=${BASH_REMATCH[1]}
  while [[ $title =~ $end_tag ]]; do
    before=${BASH_REMATCH[1]} tag=${BASH_REMATCH[2],,}
    [[ $tag =~ $release_word ]] || break
    title=$before
  done
  title=${title//_s /\'s }

  new=$(printf '%s S%02dE%02d' "$file_show" "$((10#$file_season))" "$((10#$ep))")
  [[ -n $ep2 ]] && new+=$(printf -- '-E%02d' "$((10#$ep2))")
  [[ -n $title ]] && new+=" - $title"
  new+=".$ext"

  [[ $new == "$name" ]] && continue   # already named that way
  if [[ -e $dir/$new ]]; then
    echo "skip (exists): $name -> $new" >&2
    continue
  fi
  echo "$name -> $new"
  if ((apply)); then mv -n -- "$path" "$dir/$new"; fi
  count=$((count + 1))
done
if ((apply)); then echo "renamed $count files"; else echo "$count files would be renamed; run again with --apply to do it"; fi
