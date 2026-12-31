x='a  B'
p='a'
a=(ba aaa 'x y')
set -- A 'ab c' a
cat < <(printf '%s:' "${x/%$p/${n:-Z}}" "${a[@]: $((${u:-$((${u:-4}))})):2}" "${2:-x}")
