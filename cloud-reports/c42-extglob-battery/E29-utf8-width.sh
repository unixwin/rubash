shopt -s extglob
LC_ALL=C.UTF-8
for v in 'é' x xy '€' ab ''
do
    [[ $v == @(?|xy) ]]
    printf '%s' "$?"
done
printf '\n'
