#!/usr/bin/env bash
# Run from the checkout root. Give each collection a new output directory.
set -euo pipefail
export LC_ALL=C
case_dir=cloud-reports/c32-param-opt/cases
name=${1:?usage: profile.sh CASE ITERATIONS OUTPUT_DIR [cpu|heap]}
count=${2:?missing iteration count}
dest=${3:?missing output directory}
mode=${4:-cpu}
test -f "$case_dir/$name.sh"
mkdir -p "$dest"
exp=$dest/$name-$mode.er
case $mode in
    cpu) collect=(-p hi)
         report=(-limit 40 -functions -sort i.%totalcpu -functions) ;;
    heap) collect=(-p off -H on)
          report=(-limit 60 -metrics i+heapalloccnt:i+heapallocbytes:name -functions) ;;
    *) exit 2 ;;
esac
env -i PATH=/usr/bin:/bin LC_ALL=C timeout 90s \
    gprofng collect app "${collect[@]}" -F off -a off -o "$exp" \
    target/release/rubash "$case_dir/$name.sh" "$count"
gprofng display text "${report[@]}" "$exp" \
    | sed 's/[[:space:]]*$//' > "$dest/$name-$mode.txt"
