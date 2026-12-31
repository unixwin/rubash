BASH_TRAPSIG=global
f() {
    local BASH_TRAPSIG=local
    trap 'printf "signal=%s\n" "$BASH_TRAPSIG"' USR2
    kill -USR2 "$$"
    printf 'function=%s\n' "$BASH_TRAPSIG"
}
f
printf 'outer=%s\n' "$BASH_TRAPSIG"
