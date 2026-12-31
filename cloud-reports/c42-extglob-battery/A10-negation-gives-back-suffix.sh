shopt -s extglob
for v in at cat carat cabat caveat caratat
do
    [[ $v == !(cab|car)at ]]
    printf '%s' "$?"
done
printf '\n'
