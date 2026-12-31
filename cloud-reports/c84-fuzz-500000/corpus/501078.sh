a=('' 'a*' 'a:a')
p='a'
set -- '' 'a*' 'x y'
x='aba'
printf '%s\n' "${a[*]/$p/}" "${@: -2}" $((${#@} * $(printf %s $((${#x} * 2)))))
