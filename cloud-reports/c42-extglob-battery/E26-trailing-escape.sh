shopt -s extglob
p='@(a|b)\'
for v in a 'a\' b 'b\' 'b*'
do
    [[ $v == $p ]]
    printf '%s' "$?"
done
printf '\n'
