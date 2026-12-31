set -m
sleep 2 &
jobs -l >list
read mark leader state cmd <list
echo "$mark/$state/$cmd"
test "$leader" = "$!"
