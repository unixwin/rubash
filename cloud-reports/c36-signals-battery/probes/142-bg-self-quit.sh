/usr/bin/dash -c 'kill -QUIT $$; echo passed' &
wait "$!"
echo status-$?
