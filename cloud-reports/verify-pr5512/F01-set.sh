trap 'echo P' EXIT
trap '' USR2
(trap 'x' TERM; trap -p)
