shopt -u extglob
for v in '!' 'ohah!' 'o!' ah
do
    [[ $v == *(oh|ah)! ]]
    printf '%s' "$?"
done
printf '\n'
