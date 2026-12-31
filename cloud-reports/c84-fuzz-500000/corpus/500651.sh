a=('a b' '' aba)
x='aba'
n=2
printf '%s:' "${a[1]/#[ab]/X}" "${a[1]#[aA]?}" "${x: $((n * 2)):2}" > >(cat)
