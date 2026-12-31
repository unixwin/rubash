shopt -s extglob
for v in rd/.ini rd/.rc rd/0rc rd/s/.ini rd/ini
do
    [[ $v == rd/@(*.ini|?rc) ]]
    printf '%s' "$?"
done
printf '\n'
