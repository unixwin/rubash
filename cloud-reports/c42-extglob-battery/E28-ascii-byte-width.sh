shopt -s extglob
for v in 'é' x xy '€' ab ''
do
    [[ $v == @(?|xy) ]]
    printf '%s' "$?"
done
printf '\n'
