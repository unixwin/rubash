#!/usr/bin/env bash
# The caller supplies two private FIFOs. No record after the header is
# available to mapfile until its first callback has run.
[[ -p ./first.fifo && -p ./accepted.fifo ]] || exit 64
produce() {
    printf 'build %d\n' "$i"
    if [[ $request == map ]]; then
        IFS= read -r ack < ./first.fifo && [[ $ack == next ]] || exit 91
        printf 'job %d ready\n' "$i"
    fi
    IFS= read -r ack < ./accepted.fifo && [[ $ack == accepted ]] || exit 92
    exit "$((17 + i % 2))"
}
mark() {
    printf 'callback %s [%s] %s\n' "$1" "$2" "${#rows[@]}"
    if [[ $1 == 0 ]]; then
        printf 'next\n' > ./first.fifo || exit 93
    fi
}
while IFS= read -r request; do
    for ((i=0; i<32; i++)); do
        case $request in
            map)
                mapfile -n 2 -C mark -c 1 -t rows < <(produce) || exit 31
                producer=$!
                printf 'batch %s [%s] [%s]\n' "${#rows[@]}" "${rows[0]}" "${rows[1]}"
                ;;
            fd)
                exec {fd}< <(produce) || exit 32
                producer=$!
                IFS= read -r record <&"$fd" || exit 33
                exec {fd}<&- || exit 34
                printf 'first [%s]\n' "$record"
                ;;
            *) exit 64 ;;
        esac
        printf 'accepted\n' > ./accepted.fifo || exit 35
        wait "$producer"
        printf 'producer %s\n' "$?"
    done
done
