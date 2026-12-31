BASH_TRAPSIG=keep
trap 'echo unexpected' USR1
trap '' USR1
kill -USR1 "$$"
printf 'ignored=%s value=%s\n' "$?" "$BASH_TRAPSIG"
