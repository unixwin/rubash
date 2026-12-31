seq 100001 > >(read line; echo "first=$line")
echo "writer=$?" >&2
