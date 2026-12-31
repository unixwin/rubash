shopt -s extglob
for v in 'q)r' qr s q r
do
    [[ $v == @(q\)r|s) ]]
    printf '%s' "$?"
done
printf '\n'
