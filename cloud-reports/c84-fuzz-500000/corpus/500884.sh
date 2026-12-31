g='*'
x='a:b:c'
a=('a b' '' aba)
printf '%s\n' d/*/$g* ${x//[ab]/} $((${#a[*]} - 4)) >&2
