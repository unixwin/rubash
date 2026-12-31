shopt -s extglob
for v in x ax bx abx cdx bax zx
do
    [[ $v == +(@(ab|cd)|!(a|b))x ]]
    printf '%s' "$?"
done
printf '\n'
