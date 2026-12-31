trap '' USR1
( trap - USR1; /usr/bin/perl -e 'print $SIG{USR1} || "default", "\n"' ) &
wait "$!"
trap -p USR1
