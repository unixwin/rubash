a=('a b' '' aba)
x='a b a'
set -- pre"$(cat <(printf '<%s>\n' ${a[*]@U} "${a[*]}" "$((${u:-2}))"))"R "${x: -1:$((${u:-$((${u:-2} & 3))}))}"
printf '%s\n' "$#" "$@"
