a=('' 'a*' 'a:a')
n=5
x='aba'
p='[aB]'
for i in ${v:-${a[*]: $(((n ^ ${#x}) % 3)):$(($(printf %s $((${u:-1} + 1))) * 2))}} ${x/#?/} ${a[*]/$p/$((5 * 2))}; do printf '<%s>\n' "$i"; done
