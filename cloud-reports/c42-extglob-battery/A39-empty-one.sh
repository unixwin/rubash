shopt -s extglob
for v in '' '@()' z
do
    [[ $v == @() ]]
    printf '%s' "$?"
done
printf '\n'
