shopt -s nullglob
g='*'
x=''
r=x
a=(ba aaa 'x y')
for i in d/${u:-?[12]}.* d/*/$g.?xt "${!r}" $((${#a[1]} * ${u:-1})); do printf '<%s>\n' "$i"; done
