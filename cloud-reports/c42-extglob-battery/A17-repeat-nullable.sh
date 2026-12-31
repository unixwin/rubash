shopt -s extglob
for v in w uw uvw uuuvw xw vu
do
    [[ $v == *(?(u)|v)w ]]
    printf '%s' "$?"
done
printf '\n'
