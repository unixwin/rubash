x='a*b?'
a=(ba aaa 'x y')
p='*a'
for i in "${x:-${a[@]%*a}}" "${x/#$p/}" $((${#a[1]} * (${u:-3} != ${u:-1}))); do printf '<%s>\n' "$i"; done
