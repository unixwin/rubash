trap 'echo synthetic' CHLD
kill -CHLD $$
echo status-$?
