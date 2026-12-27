#!/usr/bin/env bash
# One request opens, reads and closes 32 dynamic descriptors in sequence.
# Based on Shellbench jobs2_ps_fd_dyn_read at 815d1de3606dc122fe016c3839fff72a74c1d482.
while IFS= read -r request; do
    for ((i = 0; i < 32; i++)); do
        case $request in
            stream) exec {fd}< <(echo hi) || exit 1 ;;
            replay) exec {fd}<<<hi || exit 1 ;;
            *) exit 64 ;;
        esac
        read x <&$fd || exit 2
        exec {fd}<&- || exit 3
        [[ $x == hi ]] || exit 4
    done
    printf '%d %s\n' "$i" "$x" || exit 5
done
