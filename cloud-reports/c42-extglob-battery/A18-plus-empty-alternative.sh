shopt -s extglob
for v in '' y yo yoyo yoy
do
    [[ $v == +(|yo) ]]
    printf '%s' "$?"
done
printf '\n'
