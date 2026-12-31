a=(ba aaa 'x y')
x='Az ab'
n=3
g='*'
printf '%s:' "${a[1]:-$(printf '[%s]' "${x##*a}" "$(((${u:-3}?${#x}:n) % 3))")}" d/$g*
