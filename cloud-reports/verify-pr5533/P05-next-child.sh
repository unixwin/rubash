# The two external commands outside the trap should cause 1 then 2 actions.
n=0
trap 'echo chld; /bin/true; echo after; if (( ++n >= 5 )); then exit 92; fi' CHLD
/bin/true
echo one
/bin/true
echo two
