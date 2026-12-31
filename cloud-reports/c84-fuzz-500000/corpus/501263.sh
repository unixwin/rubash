a=('a b' '' aba)
p='a*'
for i in $((${u:-$((${#a[0]} * 2))} % 3)) "${a[*]/$p/X}"; do printf '<%s>\n' "$i"; done
