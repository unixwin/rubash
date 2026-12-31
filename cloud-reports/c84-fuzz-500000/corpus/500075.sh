a=(A 'b c' a)
p='?b*'
g='?'
x='abBA'
n=4
printf '%s:' "${a[*]/#$p/X}" d/*/$g.?xt "${a[$(((${#x} * n) * 2))%3]}" >&2
