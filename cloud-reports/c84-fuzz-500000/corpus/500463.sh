set -- a bb aba
n=2
a=(A 'b c' a)
x='Az ab'
s=$(printf '%s:' "$(((${u:-$((${#@}))} & (n?${u:-2}:${u:-3})) & 3))" $((($(printf %s $((1 + 1)))?0:${#a[0]}))) "${x##*a}")
printf '%s\n' "${s//a/_}"
