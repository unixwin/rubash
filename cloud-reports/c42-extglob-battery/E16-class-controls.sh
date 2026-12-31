shopt -s extglob
for v in $'\n@' $'\r@' $'\t@' ' @' @ $'\x7f@'
do
    [[ $v == ?([[:cntrl:]])@ ]]
    printf '%s' "$?"
done
printf '\n'
