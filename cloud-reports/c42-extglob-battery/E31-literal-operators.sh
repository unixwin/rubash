shopt -s extglob
for v in '!' + @ '?' '*' x '**'
do
    [[ $v == @("!"|"+"|"@"|"?"|"*") ]]
    printf '%s' "$?"
done
printf '\n'
