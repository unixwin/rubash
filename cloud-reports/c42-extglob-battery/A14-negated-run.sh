shopt -s extglob
for v in '' ha hoha 'hoha!' haha h
do
    [[ $v == !(*(ha|ho)) ]]
    printf '%s' "$?"
done
printf '\n'
