n=10 step='n++' ref=step
f() {
    local n=2
    printf '%s %s\n' "$((ref))" "$n"
}
f
printf '%s %s\n' "$((ref))" "$n"
