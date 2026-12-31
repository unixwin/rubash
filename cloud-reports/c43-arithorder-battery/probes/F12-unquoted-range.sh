take() {
    printf '<%s>' "$@"
    printf ' i=%s\n' "$i"
}
i=2
take pre$((--i)) $((i++))$((++i)) $((i--))post
