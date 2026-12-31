shopt -s extglob
for v in 'x y' 'x	y' 'x
y' 'x  	y' xy
do
    [[ $v == x+([[:blank:]])y ]]
    printf '%s' "$?"
done
printf '\n'
