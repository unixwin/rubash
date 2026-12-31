set -- 'a b' '' ba
x='a/a.b'
a=(ba aaa 'x y')
printf '<%s>\n' "$@" "${x/%a/}" "${a[@]/[ab]/}" $((${#a[1]} + (2 == ${#@}))) > >(cat)
