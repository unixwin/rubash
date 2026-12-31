a=('a b' '' aba)
x='aba'
r=x
set -- '' 'a*' 'x y'
printf '%s:' "${a[@]#[aA]?}" "${!r}" $((${#@} + ${u:-3}))
