shopt -s extglob
for v in '' 123 4 x9 '^' / 5/
do
    [[ $v == *([^0-3]) ]]
    printf '%s' "$?"
done
printf '\n'
