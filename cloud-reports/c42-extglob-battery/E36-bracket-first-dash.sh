shopt -s extglob
for v in - 0 1 a g ''
do
    [[ $v == @([-0]|[a-f]) ]]
    printf '%s' "$?"
done
printf '\n'
