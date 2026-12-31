shopt -s extglob
for v in '' ash fir fire ASH ashfir
do
    [[ $v == !(ash|fir) ]]
    printf '%s' "$?"
done
printf '\n'
