shopt -s extglob
for v in '' suny sunny sun nyy sunnny yy
do
    [[ $v == *(su|n)+(ny|y) ]]
    printf '%s' "$?"
done
printf '\n'
