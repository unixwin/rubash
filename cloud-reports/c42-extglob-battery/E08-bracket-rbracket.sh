shopt -s extglob
for v in ']' v ']v]' '[' ']]' ''
do
    [[ $v == +([]v]) ]]
    printf '%s' "$?"
done
printf '\n'
