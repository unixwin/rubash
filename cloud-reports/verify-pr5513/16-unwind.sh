f() {
    trap 'printf "signal=%s\n" "$BASH_TRAPSIG"; return 42' USR1
    kill -USR1 "$$"
    echo unreachable
}
f
printf 'returned=%s value=%s\n' "$?" "${BASH_TRAPSIG-unset}"
