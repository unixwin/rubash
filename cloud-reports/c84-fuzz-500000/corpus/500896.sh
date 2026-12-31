a=('a b' '' aba)
x='aba'
for i in $((4 & 3)) "${a[$(((${#x}?0:${u:-5}) & 3))%3]}"; do printf '<%s>\n' "$i"; done
