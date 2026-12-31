shopt -s extglob
for v in 1 bcd2 ad20q d c11q 7 0x
do
    [[ $v == ?(@(a|b))*(c|d)+([0-2])!(q) ]]
    printf '%s' "$?"
done
printf '\n'
