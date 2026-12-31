shopt -s extglob
for v in a z d ef efg - '!'
do
    [[ $v == @([!a-c]|ef) ]]
    printf '%s' "$?"
done
printf '\n'
