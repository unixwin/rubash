a=('a b' '' aba)
x='Az ab'
r=x
p='?'
cat <(printf '<%s>\n' "${v:-${a[$(($(printf %s $((0 * 2)))))%3]}}" ${!r} "${a[@]/%$p/${n:-Z}}")
