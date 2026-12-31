shopt -s extglob
choices='lager|porter'
for v in ale lager porter 'lager|porter' ''
do
    [[ $v == @($choices|ale) ]]
    printf '%s' "$?"
done
printf '\n'
