shopt -s extglob
for v in '' as is asis isas asasis
do
    [[ $v == ?(as)?(is) ]]
    printf '%s' "$?"
done
printf '\n'
