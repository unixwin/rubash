trap 'old' HUP
(
    trap 'one' HUP
    trap 'two' TERM
    trap 'three' HUP
    trap -p
    trap - TERM
    trap -p
)
