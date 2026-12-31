trap '' TERM
/usr/bin/dash -c 'kill -TERM $$; echo survived' &
wait "$!"
echo result-$?
