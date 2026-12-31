shopt -s extglob
for v in end rend rareerend stend eend aend zrend
do
    [[ $v == @(!(+(r|@(ee|a)))|s?(t))end ]]
    printf '%s' "$?"
done
printf '\n'
