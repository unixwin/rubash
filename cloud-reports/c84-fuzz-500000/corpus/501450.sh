g='[ab]?'
a=(ba aaa 'x y')
for i in pred/$g:$# "${a[$((${u:-$((${u:-4} % 3))} + 1))%3]}"; do printf '<%s>\n' "$i"; done
