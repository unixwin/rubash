observe() {
    printf '%s %s %s\n' "$1" "$2" "$counter"
    (( counter+=$1 ))
}
run() {
    local counter=4
    observe "$((counter--))" "$((--counter))"
    printf 'inner=%s\n' "$counter"
}
counter=22
run
printf 'outer=%s\n' "$counter"
