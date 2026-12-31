x='abBA'
a=('a b' '' aba)
set -- '' 'a*' 'x y'
for i in "${u:-${x: -1:2}}" "${#x}" $((${#a[0]} * ${#@})); do printf '<%s>\n' "$i"; done
