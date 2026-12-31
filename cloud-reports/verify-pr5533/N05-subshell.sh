trap 'echo parent' USR1
( trap 'echo child' USR1; kill -USR1 "$BASHPID"; echo child-end )
kill -USR1 $$
