x='abBA'
r=x
p='*a'
g='?'
a=(A 'b c' a)
s=$(printf '%s\n' "$(cat <(cat <(printf '<%s>\n' "${v:-${!r}}" ${x##$p} d/*/$g.?xt)))" "${x: -1:2}" "${a[*]^a}")
printf '%s\n' "${s//a/_}"
