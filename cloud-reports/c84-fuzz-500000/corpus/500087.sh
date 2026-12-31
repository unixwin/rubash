x='a  B'
a=(A 'b c' a)
set -- A 'ab c' a
set -- $(printf '<%s>\n' "${x,,}" "${a[*]^a}") "${a[1]^a}" "${@:1:2}"
printf '%s\n' "$#" "$@"
