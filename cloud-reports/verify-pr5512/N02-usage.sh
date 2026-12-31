trap 'old' TERM
(
    trap -p -P TERM
    rc=$?
    trap -p
    exit "$rc"
)
