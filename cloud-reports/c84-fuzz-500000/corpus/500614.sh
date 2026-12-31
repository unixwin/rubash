a=(ba aaa 'x y')
x=''
n=4
set -- a bb aba
cat <(printf '[%s]' "${#a[*]}" ${x/#[ab]/} $(($(printf %s $(((n - ${#@})))) & 3)))
