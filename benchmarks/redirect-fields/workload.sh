#!/usr/bin/env bash
# Split 1,024 package:label records into tab-separated fields. The last
# field can be empty, contain spaces, or retain a colon and a backslash.
batch() {
    for ((i = 0; i < 256; i++)); do
        for record in 'core:1.2.3' 'tools:release build' 'extras:' 'docs:part:one\two'; do
            IFS=: read -r package label <<< "$record" || return 1
            printf '%s\t%s\n' "$package" "$label" || return 1
        done
    done
}

case ${1:-cold} in
    cold) batch ;;
    warm)
        batch || exit 1
        start=$EPOCHREALTIME
        batch || exit 1
        stop=$EPOCHREALTIME
        # Keep clocks off stdout/stderr and outside the measured region.
        set -C
        printf '%s\n%s\n' "$start" "$stop" > "$2"
        ;;
    *) exit 64 ;;
esac
