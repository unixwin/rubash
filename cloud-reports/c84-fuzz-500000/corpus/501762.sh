x='a  B'
set -- 'a b' '' ba
a=(ba aaa 'x y')
r=x
printf '[%s]' $(cat <(printf '[%s]' $(cat <(printf '[%s]' "${x/%?/X}" ${@: -2})) "${a[@]^a}" "${!r}") <(printf '%s\n' d/${u:-[!b]*}.?xt "${a[1]: $((${u:-2} % 3)):2}" "${!r}")) "$((2 % 3))" >&2
