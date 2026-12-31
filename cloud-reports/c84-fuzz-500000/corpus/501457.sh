g='a*'
x='a/a.b'
p='a'
r=x
set -- A 'ab c' a
a=('' 'a*' 'a:a')
b=($(printf '[%s]' ad/*/$(printf %s "$g")R ${x/%$p/${n:-Z}} "${!r}") ${x: -1:2} ${2:-x})
(( ${#b[@]} > $((${#a[0]})) ))
