a=(ba aaa 'x y')
x='a*b?'
r=x
shopt -s globstar
n=5
for i in "${v:-${u-${a[1]@U}}}" "${!r}" d/**/[ab]$((n % 2 + 1)).?xt; do printf '<%s>\n' "$i"; done
