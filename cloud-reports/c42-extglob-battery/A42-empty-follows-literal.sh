shopt -s extglob
for v in q qx qxx ''
do
    [[ $v == q@(|x) ]]
    printf '%s' "$?"
done
printf '\n'
