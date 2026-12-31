shopt -s extglob
for v in a/b a.b xz x/a/z x/.z x/z/
do
    [[ $v == @(a?b|x*z) ]]
    printf '%s' "$?"
done
printf '\n'
