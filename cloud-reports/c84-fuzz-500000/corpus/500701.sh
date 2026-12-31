a=(A 'b c' a)
x='a:b:c'
n=1
r=x
cat <(cat <(printf '<%s>\n' $(printf '%s:' ${a[1]:-${x//a/${n:-Z}}} "${x: -1:$(((n ^ n)))}") "${!r}"))
