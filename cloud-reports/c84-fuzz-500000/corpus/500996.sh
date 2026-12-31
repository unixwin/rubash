a=(ba aaa 'x y')
p='a*'
shopt -s dotglob
g='[ab]?'
x='Az ab'
cat <(printf '<%s>\n' "$((1 % 3))" ${a[*]%$p} d/*/$g.?xt) <(printf '<%s>\n' "${#a[*]}" "${x/%$p/$(($((${u:-3} % 3)) * 2))}")
