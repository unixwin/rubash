n=0
trap 'echo in $((++n)); ((n < 3)) && kill -USR1 $$; echo out $n' USR1
kill -USR1 $$
echo end
