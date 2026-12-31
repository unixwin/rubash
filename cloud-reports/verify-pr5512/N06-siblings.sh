trap 'echo parent-signal' USR1
(trap - USR1; trap -p USR1)
(trap -p USR1)
kill -s USR1 "$$"
echo done
