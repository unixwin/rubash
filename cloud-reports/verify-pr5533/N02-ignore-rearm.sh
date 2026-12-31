trap '' USR2
kill -USR2 $$
echo ignored
trap 'echo armed' USR2
kill -USR2 $$
trap '' USR2
kill -USR2 $$
echo done
