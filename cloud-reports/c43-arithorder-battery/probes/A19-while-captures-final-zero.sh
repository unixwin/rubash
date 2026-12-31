n=4 t=0
while (( keep=--n )); do
    (( t=t*10+keep ))
done
printf '%s %s %s\n' "$n" "$t" "$keep"
