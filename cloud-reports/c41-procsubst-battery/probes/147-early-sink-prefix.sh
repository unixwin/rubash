head -c 1048576 /dev/zero > >(head -c 3 | wc -c)
