trap '' CHLD
/usr/bin/false &
wait "$!"
echo collected-$?
