a=(7 5 0 2)
i=0 n=0
while (( i<4 && (item=a[i++]) && ++n )); do
    printf '%s ' "$item"
done
printf 'i=%s n=%s item=%s\n' "$i" "$n" "$item"
