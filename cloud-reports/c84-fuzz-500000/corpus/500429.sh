x=''
r=x
a=('a b' '' aba)
for i in "${v:-${!r}}" "${a[@]: -1:1}" "${x/a/}" $((${#x} * ${u:-3})); do printf '<%s>\n' "$i"; done
