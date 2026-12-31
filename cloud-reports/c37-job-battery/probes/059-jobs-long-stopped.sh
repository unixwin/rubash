set -m
sleep 2 &
sleep .03
kill -TSTP $!
sleep .05
jobs -ls >list
read mark leader state cmd <list
echo "$mark/$state/$cmd"
test "$leader" = "$!"
