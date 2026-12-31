shopt -s extglob
for v in '' yo yoyo yoz
do
    [[ $v == *(|yo) ]]
    printf '%s' "$?"
done
printf '\n'
