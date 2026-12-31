set -- a bb aba
a=(ba aaa 'x y')
x='aba'
for i in ${w:=a${@: -2}_} "${a[$(($(printf %s $((${#x}))) & 3))%3]}"; do printf '<%s>\n' "$i"; done
