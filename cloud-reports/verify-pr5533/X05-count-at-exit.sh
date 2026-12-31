# Only the count after USR1 is observable here, independently of trace order.
n=0
trap 'n=$((n+1)); if (( n == 1 )); then /bin/true; fi' CHLD
trap ':' USR1
/bin/true
kill -USR1 $$
echo count=$n
test "$n" -eq 2
