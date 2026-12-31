shopt -s extglob
for v in '[' ']' end '[end'
do
    [[ $v == @([[]|end) ]]
    printf '%s' "$?"
done
printf '\n'
