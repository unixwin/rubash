trap 'old' TERM
(
    trap x BOGUS
    rc=$?
    trap -p
    exit "$rc"
)
