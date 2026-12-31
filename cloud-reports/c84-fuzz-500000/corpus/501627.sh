x='a:b:c'
a=(ba aaa 'x y')
set -- A 'ab c' a
cat <(printf '[%s]' ${v:-${x/a/<&>}} "${a[1]^a}" $((${#a[0]} - ${u:-3}))) <(printf '%s\n' "${a[@]^^}" "${a[@]#[aA]?}" "$*")
