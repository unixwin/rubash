a=('a b' '' aba)
x='a  B'
p='a*'
printf '%s\n' d/*.?xt "${a[1]/[ab]/<&>}" "${x/$p/<&>}" $((${#x} + 3))
