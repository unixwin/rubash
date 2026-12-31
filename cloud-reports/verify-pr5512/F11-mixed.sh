trap 'old' HUP
(
    trap 'local' USR1 BOGUS TERM
    rc=$?
    trap -p
    exit "$rc"
)
