a=(A 'b c' a)
n=4
x='a/a.b'
r=x
printf '%s:' $(printf '[%s]' ${a[1]} "$(((n * n) * 2))") ${!r}
