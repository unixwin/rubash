shopt -s extglob
for v in prepost presunpost presunsunpost post
do
    [[ $v == pre@(sun|)post ]]
    printf '%s' "$?"
done
printf '\n'
