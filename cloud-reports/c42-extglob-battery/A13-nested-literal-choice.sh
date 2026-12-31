shopt -s extglob
for v in un undo redo re redodo undodo
do
    [[ $v == @(un?(do)|re+(do)) ]]
    printf '%s' "$?"
done
printf '\n'
