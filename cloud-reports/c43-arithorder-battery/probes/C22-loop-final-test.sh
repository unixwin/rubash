n=3 draws=0 sum=0
while (( draws++, n-- )); do
    (( sum+=n ))
done
printf '%s %s %s\n' "$n" "$draws" "$sum"
