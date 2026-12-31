n=0
trap 'echo hit=$((++n))' USR1
kill -USR1 $$
:
kill -USR1 $$
echo total=$n
