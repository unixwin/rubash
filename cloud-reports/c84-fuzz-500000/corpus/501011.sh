a=(ba aaa 'x y')
set -- '' 'a*' 'x y'
x='aba'
printf '%s:' "$(printf '%s\n' "${a[1]#*a}" "$((${#@}))" "${x/#[ab]/${n:-Z}}")" ${x: 1:$(($((${#a[*]} % 3)) & 3))} > >(cat)
