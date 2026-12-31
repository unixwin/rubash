shopt -s extglob
LC_ALL=C.UTF-8
for v in oak 'é' 'π' '漢' 1 A2
do
    [[ $v == +([[:alpha:]]) ]]
    printf '%s' "$?"
done
printf '\n'
