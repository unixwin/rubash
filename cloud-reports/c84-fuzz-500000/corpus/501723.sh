g='?'
set -- A 'ab c' a
a=(ba aaa 'x y')
s=$(printf '[%s]' pred/$(printf %s "$g").?xt_ "${@: -2}" "${#a[0]}")
printf '%s\n' "${s//a/_}"
