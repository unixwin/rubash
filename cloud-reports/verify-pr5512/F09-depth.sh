trap 'outer' HUP
(
    trap 'middle' INT
    (trap 'inner' TERM; trap -p)
    trap 'second' USR1
    trap -p
)
trap -p
