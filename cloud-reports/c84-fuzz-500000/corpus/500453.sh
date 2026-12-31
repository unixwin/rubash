x='abBA'
a=(ba aaa 'x y')
p='a'
cat <(cat <(printf '%s:' pre"$(printf '%s:' ${x%[aA]?} $((${u:-5} * 2)))"_ "${a[@]/$p/${n:-Z}}" "${a[@]//$p/<&>}"))
