a=(ba aaa 'x y')
p='a?'
x=''
n=5
cat <(printf '[%s]' "${v:-$(printf '%s:' "${a[*]/#$p/$(((0 | 3) % 3))}" d/*/[ab]?.txt)}" "${x##a*}" ${a[$(((n * ${#a[*]}) % 3))%3]})
