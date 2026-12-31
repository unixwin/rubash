shopt -s extglob
a='o*'
for v in o oa oo 'o*' ocean
do
    [[ $v == @("$a"|o?) ]]
    printf '%s' "$?"
done
printf '\n'
