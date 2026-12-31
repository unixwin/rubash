shopt -s extglob
p='@([)]|[x])'
for v in ')' x '(' '[)]' ''
do
    [[ $v == $p ]]
    printf '%s' "$?"
done
printf '\n'
