shopt -u extglob
for v in '' ha hihi hix
do
    [[ $v == +(ha|hi) ]]
    printf '%s' "$?"
done
printf '\n'
