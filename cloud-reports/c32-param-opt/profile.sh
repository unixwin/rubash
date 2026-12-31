#!/usr/bin/env bash
# Run from the checkout root. Give each collection a new output directory.
set -euo pipefail
export LC_ALL=C
case_dir=cloud-reports/c32-param-opt/cases
name=${1:?usage: profile.sh CASE ITERATIONS OUTPUT_DIR}
count=${2:?missing iteration count}
dest=${3:?missing output directory}
test -f "$case_dir/$name.sh"
mkdir -p "$dest"
exp=$dest/$name.er
env -i PATH=/usr/bin:/bin LC_ALL=C timeout 90s \
    gprofng collect app -p hi -F off -a off -o "$exp" \
    target/release/rubash "$case_dir/$name.sh" "$count"
gprofng display text -limit 40 -functions -sort i.%totalcpu -functions "$exp" \
    | sed 's/[[:space:]]*$//' > "$dest/$name.txt"
