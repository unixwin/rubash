head -c 1048576 /dev/zero > >(exit 32)
echo "send=$?"
wait "$!"
