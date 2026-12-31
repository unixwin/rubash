a=(ba aaa 'x y')
x='a  B'
for i in "${#a[*]}" $(((${u:-$((${u:-5}))} ^ ${#x}) * 2)) ${#a[0]}; do printf '<%s>\n' "$i"; done
