n=2
a=(A 'b c' a)
p='a'
for i in $((n * 2)) ${a[*]##$p} "$((n))"; do printf '<%s>\n' "$i"; done
