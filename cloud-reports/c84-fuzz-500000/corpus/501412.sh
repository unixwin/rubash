x='aba'
p='?b*'
a=(ba aaa 'x y')
b=("$(printf '%s:' "${x//$p/X}" d/z?.?xt "${a[1]@U}")" ${#a[*]})
(( ${#b[@]} > $(($(printf %s $(((${u:-2} & 5)))) & 3)) ))
