trap '' PIPE
/usr/bin/seq 150000 > >(head -n1)
