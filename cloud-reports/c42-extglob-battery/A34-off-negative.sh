shopt -u extglob
for v in '' dark dim dimmer
do
    [[ $v == !(dark|dim) ]]
    printf '%s' "$?"
done
printf '\n'
