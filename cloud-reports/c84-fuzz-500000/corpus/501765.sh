x='a*b?'
r=x
a=('a b' '' aba)
for i in "${u-${x:-${!r}}}" $((1)) "${a[*]: 1:1}"; do printf '<%s>\n' "$i"; done
