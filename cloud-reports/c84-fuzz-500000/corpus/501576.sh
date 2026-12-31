a=(ba aaa 'x y')
p='a*'
x='a/a.b'
r=x
set -- a bb aba
printf '%s\n' ${a[1]/#?/${n:-Z}} "${a[*]/%$p/${n:-Z}}" "${!r}" $((${#@} + (${#@} < ${u:-1})))
