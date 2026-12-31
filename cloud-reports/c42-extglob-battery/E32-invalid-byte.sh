shopt -s extglob
single=$'\xff'
pair=$'\xff\x7f'
for v in "$single" "$pair" '?' f
do
    [[ $v == @(?|f) ]]
    printf '%s' "$?"
done
printf '\n'
