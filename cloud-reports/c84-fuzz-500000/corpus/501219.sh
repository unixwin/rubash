a=('a b' '' aba)
x='a/a.b'
p='?'
printf '%s:' aa${a[$(($(printf %s $((${#a[0]}))) + 1))%3]}R:$# "${x%%$p}" > >(cat)
