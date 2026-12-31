a=(7 1 0 6)
for ((i=0, total=0; item=a[i++]; total+=item)); do
    printf '%s@%s ' "$item" "$i"
done
printf 'stop=%s i=%s total=%s\n' "$item" "$i" "$total"
