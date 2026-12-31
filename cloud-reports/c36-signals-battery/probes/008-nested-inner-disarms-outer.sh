trap 'trap - USR1; echo removed' USR2
trap 'kill -USR2 $$; trap -p USR1' USR1
kill -USR1 $$
trap -p USR1 USR2
