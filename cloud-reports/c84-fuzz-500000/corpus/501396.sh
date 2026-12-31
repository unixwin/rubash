x='aba'
a=(A 'b c' a)
s=$(printf '%s:' "${x:-${x%*a}}" ${a[$(((${#x}?${u:-3}:0) + 1))%3]})
printf '%s\n' "${s//a/_}"
