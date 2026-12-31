shopt -s extglob
for v in '?' '?:?' x 'x?' ''
do
    [[ $v == +(\?|:) ]]
    printf '%s' "$?"
done
printf '\n'
