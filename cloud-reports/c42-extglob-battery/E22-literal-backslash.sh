shopt -s extglob
for v in 'x\y' xy x/y z 'x\\y'
do
    [[ $v == @(x\\y|z) ]]
    printf '%s' "$?"
done
printf '\n'
