shopt -s extglob
for v in pea pie pin 'pi?' pi
do
    [[ $v == @(pea|$(printf "pi?")) ]]
    printf '%s' "$?"
done
printf '\n'
