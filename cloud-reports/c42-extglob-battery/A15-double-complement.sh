shopt -s extglob
for v in stem bud budbud '' 'stem!'
do
    [[ $v == !(!(stem|bud)) ]]
    printf '%s' "$?"
done
printf '\n'
