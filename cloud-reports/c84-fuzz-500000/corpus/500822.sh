a=(ba aaa 'x y')
x='a b a'
for i in ${a[1]#*a} "${a[*]}" "${x//[ab]/X}" $((${#a[@]} * 3)); do printf '<%s>\n' "$i"; done
