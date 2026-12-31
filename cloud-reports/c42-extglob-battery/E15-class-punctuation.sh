shopt -s extglob
for v in '?' '!' . / '|' '(' '[' a two
do
    [[ $v == @([[:punct:]]|two) ]]
    printf '%s' "$?"
done
printf '\n'
