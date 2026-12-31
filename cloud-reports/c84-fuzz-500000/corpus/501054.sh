a=('a b' '' aba)
x='a  B'
r=x
cat <(cat <(printf '[%s]' "${v:-${a[@]: $((${#x} + 1)):1}}" "${!r}"))
