shopt -s extglob
for v in 'a
b' 'a b' 'a

b' '
d' 'a
bc'
do
    [[ $v == @(a?b|*d) ]]
    printf '%s' "$?"
done
printf '\n'
