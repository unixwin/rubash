x='a b a'
r=x
set -- "${x:+${!r}}" d/*/${u:-z?}.* $((${#x} * 5))
printf '%s\n' "$#" "$@"
