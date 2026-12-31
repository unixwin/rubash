shopt -u extglob
p='+(?(n)eon)'
for v in eon neon neonneon n ''
do
    [[ $v == $p ]]
    printf '%s' "$?"
done
printf '\n'
