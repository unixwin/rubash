a=(A 'b c' a)
x='aba'
r=x
shopt -s dotglob
g='[ab]?'
n=3
printf '[%s]' "${a[*]/#[ab]/}" "${!r}" d/$g.?xt $((${#x} * n))
