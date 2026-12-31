for ((i=0, j=8, total=0; i<4; total+=j, ++i, j-=i)); do
    printf '%s:%s:%s ' "$i" "$j" "$total"
done
printf 'end=%s\n' "$total"
