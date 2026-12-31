/usr/bin/dash -c 'kill -INT $$; echo passed' &
wait "$!"
echo status-$?
