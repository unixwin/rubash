a=(A 'b c' a)
x='aba'
r=x
g='z*'
s=$(printf '%s:' ${v:-${a[@]//?/<&>}} ${!r} d/*/$g.?xt)
printf '%s\n' "${s//a/_}"
