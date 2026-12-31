x='a/a.b'
n=5
p='?'
for i in "${x: 1:$(((n & ${#x}) + 1))}" ${x%%$p}; do printf '<%s>\n' "$i"; done
