shopt -s extglob
for v in '' j je jet jade jadejet jjet
do
    [[ $v == @(jade|jet|j) ]]
    printf '%s' "$?"
done
printf '\n'
