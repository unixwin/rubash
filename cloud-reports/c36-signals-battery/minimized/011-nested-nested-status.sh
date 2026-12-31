trap 'echo $?' 23
trap 'kill -23 $$' 10
kill -10 $$
echo
