a=(A 'b c' a)
x='a:b:c'
for i in $((${#a[1]} + 1)) "${x: 1:1}" "${a[1]@U}"; do printf '<%s>\n' "$i"; done
