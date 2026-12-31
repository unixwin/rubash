shopt -s extglob
for v in '' '+()' a
do
    [[ $v == +() ]]
    printf '%s' "$?"
done
printf '\n'
