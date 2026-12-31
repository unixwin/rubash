g='?'
set -- a bb aba
a=(ba aaa 'x y')
n=3
printf '[%s]' d/$g.* ${#@} $((${#a[*]} + n))
