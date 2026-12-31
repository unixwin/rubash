shopt -s extglob
for v in m n . '[' mm
do
    [[ $v == @([[.m.]]|n) ]]
    printf '%s' "$?"
done
printf '\n'
