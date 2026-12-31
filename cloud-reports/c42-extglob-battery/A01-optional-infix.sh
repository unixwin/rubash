shopt -s extglob
for v in kes kepts keys keptys keyys ke
do
    [[ $v == ke?(pt|y)s ]]
    printf '%s' "$?"
done
printf '\n'
