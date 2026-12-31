shopt -s extglob
for v in .a . .. /.a a ''
do
    [[ $v == +(?|[a-z]) ]]
    printf '%s' "$?"
done
printf '\n'
