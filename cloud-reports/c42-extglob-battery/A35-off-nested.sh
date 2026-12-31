shopt -u extglob
for v in '' ab 'abab!' ca 'ca!' abca
do
    [[ $v == @(*(ab)|+(ca))?(!) ]]
    printf '%s' "$?"
done
printf '\n'
