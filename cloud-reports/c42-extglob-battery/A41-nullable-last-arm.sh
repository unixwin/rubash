shopt -s extglob
for v in '' s t st
do
    [[ $v == @(s|?(t)) ]]
    printf '%s' "$?"
done
printf '\n'
