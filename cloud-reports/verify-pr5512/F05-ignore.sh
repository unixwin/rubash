trap 'old' USR1 TERM
trap '' HUP
(trap '' USR1; trap -p)
