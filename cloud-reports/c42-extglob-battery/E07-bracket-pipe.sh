shopt -s extglob
for v in a b 'a|b' ab 'a[b'
do
    [[ $v == @(a[|]b|a) ]]
    printf '%s' "$?"
done
printf '\n'
