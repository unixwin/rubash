trap 'old' TERM
(
    trap -P TERM
    trap -- '-local' INT
    trap -P TERM INT
)
