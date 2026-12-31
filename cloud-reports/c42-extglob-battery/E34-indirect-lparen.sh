shopt -s extglob
p='+([(]|z)'
for v in '(' '(z(' z ')' '()'
do
    [[ $v == $p ]]
    printf '%s' "$?"
done
printf '\n'
