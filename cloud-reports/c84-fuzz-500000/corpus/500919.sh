a=('a b' '' aba)
x=''
r=x
set -- A 'ab c' a
cat < <(printf '[%s]' $(cat <(cat <(printf '[%s]' $(cat <(printf '<%s>\n' $(($((${u:-$((${#a[0]} * 2))} & 3)) % 3)) "${!r}")) "${2:-x}"))) ${x/%?/X} "$((${u:-2} & 3))")
