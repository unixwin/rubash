trap 'printf "<"; kill -USR2 $$ $$ $$; printf ">"' USR1
trap 'printf "U"; printf "seen\n" >&2' USR2
kill -USR1 $$
