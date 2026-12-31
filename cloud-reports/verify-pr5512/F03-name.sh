trap 'old' HUP TERM
(trap TERM; trap -p)
echo parent
trap -p
