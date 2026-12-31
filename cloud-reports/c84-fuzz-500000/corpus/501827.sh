x='a:b:c'
r=x
n=4
a=(ba aaa 'x y')
set -- a bb aba
printf '<%s>\n' $(printf '%s:' a${!r}R "$(((${u:-1} & n) * 2))" "${a[@]/#?/}") ${a[$(((${#x}?n:${u:-3}) % 3))%3]} "${@: -2}" >&2
