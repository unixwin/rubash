a=('a b' '' aba)
p='*a'
x='abBA'
printf '<%s>\n' "${a[*]#$p}" ${#x} "${x: $(($(printf %s $((5 & 3))) & 3)):2}" >&2
