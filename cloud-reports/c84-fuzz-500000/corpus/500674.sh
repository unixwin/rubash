x='a*b?'
a=(A 'b c' a)
for i in "${x/%?/${n:-Z}}" ${x: 1:1} $((${#a[*]} * ${u:-4})); do printf '<%s>\n' "$i"; done
