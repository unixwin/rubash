shopt -u extglob
for v in fox redfox redredfox
do
    [[ $v == ?(red)fox ]]
    printf '%s' "$?"
done
printf '\n'
