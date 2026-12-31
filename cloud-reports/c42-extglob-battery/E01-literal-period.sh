shopt -s extglob
for v in . .. .x x ... ''
do
    [[ $v == @(.|..|.x) ]]
    printf '%s' "$?"
done
printf '\n'
