trap 'echo job' CHLD
/usr/bin/true &
wait
echo drained-$?
