#!/usr/bin/env bash
# Separate short syscall counts. Run from the checkout root.
set -eu
work=$(realpath "$(dirname "$0")/workload.sh")
for case in reuse lines dates dates-empty; do
    tz=UTC
    if [[ $case == dates-empty ]]; then tz=; fi
    trace=target/c34-$case.strace
    timeout 30s env -i LC_ALL=C TZ="$tz" PATH=/usr/bin:/bin \
        strace -f -qq -o "$trace" -e trace=openat,write,writev \
        "$PWD/target/release/rubash" "$work" "$case" 16 </dev/null >/dev/null
    # The loop-count marker is one final write, included here.
    awk -v name="$case" '
        /openat\(.*"\/usr\/share\/zoneinfo\/UTC",.* = [0-9]+$/ { opens++ }
        /write(v)?\(1,/ { writes++; bytes += $NF }
        END { printf "%-12s UTC opens %5d   fd 1 writes %5d   bytes %6d\n",
                     name, opens, writes, bytes }
    ' "$trace"
done
