shopt -s extglob
for v in '' no go nogo n nogogo
do
    [[ $v == !(no)!(go) ]]
    printf '%s' "$?"
done
printf '\n'
