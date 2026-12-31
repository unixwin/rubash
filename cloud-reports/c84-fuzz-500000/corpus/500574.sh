x='a:b:c'
r=x
a=(ba aaa 'x y')
for i in "${!r}" "${a[@]/a/}" ${a[1]^^[ab]} $((${#a[*]} * ${#a[@]})); do printf '<%s>\n' "$i"; done
