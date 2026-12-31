shopt -s extglob
p='k@(\*|\?)'
for v in 'k*' 'k?' kz 'k\abc' 'k\*'
do
    [[ $v == $p ]]
    printf '%s' "$?"
done
printf '\n'
