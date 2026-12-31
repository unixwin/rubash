sum=0
while read -r n; do ((sum+=n)); done < <(printf '6\n7\n')
echo "$sum"
