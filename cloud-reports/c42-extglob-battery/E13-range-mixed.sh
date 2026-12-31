shopt -s extglob
for v in A a _ '[' '\' ']' '^' '`' 0 '~'
do
    [[ $v == @([A-z]|0) ]]
    printf '%s' "$?"
done
printf '\n'
