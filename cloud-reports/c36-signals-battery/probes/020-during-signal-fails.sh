trap 'echo fail-$?' ERR
trap 'echo head; false; echo tail' USR1
kill -USR1 $$
echo survived
