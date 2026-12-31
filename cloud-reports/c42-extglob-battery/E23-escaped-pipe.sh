shopt -s extglob
for v in p q 'p|q' 'rp|q' 'p|qr' r
do
    [[ $v == +(p\|q|r) ]]
    printf '%s' "$?"
done
printf '\n'
