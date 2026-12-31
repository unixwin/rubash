n=-1 count=0
until (( hit=n++>0 )); do
    (( count+=n+2 ))
done
printf '%s %s %s\n' "$hit" "$n" "$count"
