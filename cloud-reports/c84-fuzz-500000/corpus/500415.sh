x='aba'
r=x
a=('' 'a*' 'a:a')
cat <(printf '%s:' "${u-${!r}}" "${a[1]//[ab]/}" $((${#x} - ${u:-3})))
