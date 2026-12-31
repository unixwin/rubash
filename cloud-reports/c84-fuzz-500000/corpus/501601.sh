n=5
g='[!x]*'
a=('a b' '' aba)
p='?'
printf '<%s>\n' "$((n))" d/$g.txt ${a[*]%%$p}
