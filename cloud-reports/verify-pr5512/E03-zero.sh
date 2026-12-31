trap '' EXIT
trap 'old' HUP
(trap - INT; trap -p)
