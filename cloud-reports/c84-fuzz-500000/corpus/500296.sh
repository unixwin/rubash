x='a:b:c'
a=(ba aaa 'x y')
n=3
for i in "${x/%[ab]/}" "${a[@]: $(((${#x}?n:${#x}))):2}"; do printf '<%s>\n' "$i"; done
