shopt -s extglob
for v in '(' '(z(' z ')' '()'
do
    [[ $v == +([(]|z) ]]
    printf '%s' "$?"
done
printf '\n'
