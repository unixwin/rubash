shopt -s extglob
for v in re rie ripe riiipipe riippe rpe
do
    [[ $v == r*(i|ip)e ]]
    printf '%s' "$?"
done
printf '\n'
