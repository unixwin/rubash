shopt -s nullglob
g='a*'
a=(ba aaa 'x y')
n=1
x='aba'
set -- 'a b' '' ba
cat <(printf '%s\n' "$(printf '%s:' "$(cat <(printf '<%s>\n' d/$(printf %s "$g").txt "$((${u:-2} & 3))" "$((((${#a[0]}?n:4)?${u:-2}:${u:-4}) & 3))"))" "${x##[aA]?}" d/[ab]?.*)" "${@: -2}" "${a[@]: -1:2}") <(printf '%s\n' "$((n))" "$((($((${u:-2} * 2))?${#@}:1) + 1))" "${a[@]: -1:1}")
