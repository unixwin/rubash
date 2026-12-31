n=5
x='a/a.b'
p='?'
for i in "$((n & 3))" ${x%%$p}; do printf '<%s>\n' "$i"; done
