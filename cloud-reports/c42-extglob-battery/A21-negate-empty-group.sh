shopt -s extglob
for v in '' 0 '!' '()' a/b
do
    [[ $v == !() ]]
    printf '%s' "$?"
done
printf '\n'
