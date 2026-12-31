shopt -s extglob
for v in x xi xz zz xyz ''
do
    [[ $v != !(x?|?z) ]]
    printf '%s' "$?"
done
printf '\n'
