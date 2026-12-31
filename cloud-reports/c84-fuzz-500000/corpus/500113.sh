x='aba'
p='a'
a=('a b' '' aba)
for i in "${v:-${v:-${x/$p/<&>}}}" $((${u:-2} & 3)) "${a[$((${#a[0]} * 2))%3]}"; do printf '<%s>\n' "$i"; done
