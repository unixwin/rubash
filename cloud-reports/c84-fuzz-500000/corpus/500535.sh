x='a b a'
r=x
a=('' 'a*' 'a:a')
set -- A 'ab c' a
cat <(printf '%s\n' ${x:+${w:=${!r}}} "${a[*]@Q}" "${a[$(((${#@} & ${u:-2}) & 3))%3]}")
