shopt -s extglob
for v in q Q = s qs
do
    [[ $v == @([[=q=]]|s) ]]
    printf '%s' "$?"
done
printf '\n'
