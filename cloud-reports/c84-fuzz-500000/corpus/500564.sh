a=(A 'b c' a)
x='Az ab'
r=x
cat <(cat <(printf '%s:' $(printf '%s:' ${#a[0]} "${#x}" "${!r}") "${a[$(((3?1:${u:-4}) * 2))%3]}"))
