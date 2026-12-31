shopt -s extglob
for v in ab abb abab abaabb ababab abbab
do
    [[ $v == +(ab|aba)b ]]
    printf '%s' "$?"
done
printf '\n'
