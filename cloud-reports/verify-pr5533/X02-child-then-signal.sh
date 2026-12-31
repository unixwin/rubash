# The next event after a child reaped inside CHLD is an unrelated signal.
n=0
trap 'echo child=$((++n)); if (( n == 1 )); then /bin/true; fi' CHLD
trap 'echo user' USR1
/bin/true
echo between
kill -USR1 $$
echo done=$n
