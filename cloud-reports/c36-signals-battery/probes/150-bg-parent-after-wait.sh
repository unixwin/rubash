trap 'echo parent-int' INT
( trap -p INT QUIT; echo done ) &
wait "$!"
kill -INT $$
echo resumed
