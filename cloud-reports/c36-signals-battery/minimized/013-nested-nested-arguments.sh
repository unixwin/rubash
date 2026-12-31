trap 'set x' 28
trap 'kill -28 $$' 23
kill -23 $$
echo $1
