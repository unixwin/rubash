bump() { (( acc=acc*10+$1-$2 )); }
acc=0 k=4
bump "$((k++))" "$((--k))"
bump "$((++k))" "$((--k))"
printf '%s %s\n' "$k" "$acc"
