shopt -s extglob
for v in ma mam '' mmm a
do
    [[ $v == *!(ma)* ]]
    printf '%s' "$?"
done
printf '\n'
