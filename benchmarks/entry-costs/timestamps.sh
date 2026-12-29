#!/usr/bin/env bash
# One line in, one row of 512 ISO timestamps out. Read each row before the next request.
# GNU/Linux with tzdata. The optional UTC control skips a named timezone lookup.
case ${1-} in
    ''|ny)
        [[ -r /usr/share/zoneinfo/America/New_York ]] || exit 77
        export TZDIR=/usr/share/zoneinfo TZ=America/New_York
        ;;
    utc) export TZ= ;;
    *) exit 64 ;;
esac

# Two blocks of 256 one-minute log samples straddling the 2024 DST transitions.
epochs=( {1710046320..1710061620..60} {1730605920..1730621220..60} )
[[ ${#epochs[@]} == 512 ]] || exit 65
while IFS= read -r request; do
    printf '%(%Y-%m-%dT%H:%M:%S%z)T,' "${epochs[@]}" || exit "$?"
    printf '\n' || exit "$?"
done
