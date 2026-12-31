see() {
    printf '%s/%s/%s\n' "$1" "$2" "$i"
}
i=7
i=25 see "$((--i))" "$((i++))"
printf 'caller=%s\n' "$i"
