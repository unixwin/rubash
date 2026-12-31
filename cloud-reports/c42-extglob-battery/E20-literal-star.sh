shopt -s extglob
for v in '*' z abc '' '**'
do
    [[ $v == @(\*|z) ]]
    printf '%s' "$?"
done
printf '\n'
