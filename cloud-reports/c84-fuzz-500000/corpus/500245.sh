a=(ba aaa 'x y')
x='abBA'
p='a'
set -- a bb aba
printf '%s\n' "${a[@]/#a/${n:-Z}}" "${x/%$p/<&>}" $((${#@} - 3))
