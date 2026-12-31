a=(ba aaa 'x y')
x='a/a.b'
printf '%s\n' "${a[$(($(printf %s $((${#a[1]} * 2))) * 2))%3]}" "${x/%?/X}" > >(cat)
