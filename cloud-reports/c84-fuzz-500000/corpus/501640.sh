x='a  B'
r=x
p='?b*'
a=('a b' '' aba)
set -- A 'ab c' a
printf '<%s>\n' L${v:-${!r}}R ${x%%$p} "${a[@]%%[aA]?}" $((${#@} - (${#a[1]} > ${#x}))) >&2
