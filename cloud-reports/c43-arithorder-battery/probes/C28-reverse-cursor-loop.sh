i=3
a=(3 7 9)
for ((code=0; i, i>0; code=code*10+cur, sum+=cur)); do
    (( cur=a[--i] ))
done
printf '%s %s %s\n' "$code" "$sum" "$i"
