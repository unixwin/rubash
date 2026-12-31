shopt -s extglob
for v in '' mi dore mimido rem -mi
do
    [[ $v == +(do|re|mi) ]]
    printf '%s' "$?"
done
printf '\n'
