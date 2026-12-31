trap '' USR2
trap - USR2
/usr/bin/perl -e 'print $SIG{USR2} || "default", "\n"' &
wait "$!"
