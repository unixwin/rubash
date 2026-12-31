x=old
wait -np x
echo "$?/${x-unset}"
