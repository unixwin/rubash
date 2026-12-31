set -- a bb aba
x='a*b?'
r=x
a=('' 'a*' 'a:a')
cat <(printf '[%s]' ${2:-x} "${!r}" $((${#a[*]} * (${#@} & ${u:-3}))))
