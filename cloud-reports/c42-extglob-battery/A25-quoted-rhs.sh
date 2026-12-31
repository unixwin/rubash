shopt -s extglob
p='@(ax|by)'
for v in ax by '@(ax|by)' axby
do
    [[ $v == "$p" ]]
    printf '%s' "$?"
done
printf '\n'
