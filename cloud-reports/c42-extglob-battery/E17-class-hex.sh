shopt -s extglob
for v in 0x0 0xA0xf 0X2 0xzz 0x
do
    [[ $v == +(0x+([[:xdigit:]])) ]]
    printf '%s' "$?"
done
printf '\n'
