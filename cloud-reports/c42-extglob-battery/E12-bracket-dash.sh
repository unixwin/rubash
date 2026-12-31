shopt -s extglob
for v in - a-b a-d -c x ''
do
    [[ $v == +([a-c-]) ]]
    printf '%s' "$?"
done
printf '\n'
