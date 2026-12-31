shopt -s extglob
for v in ')' x '(' '[)]' ''
do
    [[ $v == @([)]|[x]) ]]
    printf '%s' "$?"
done
printf '\n'
