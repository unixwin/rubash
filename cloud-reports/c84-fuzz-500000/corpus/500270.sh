a=('' 'a*' 'a:a')
x='Az ab'
r=x
for i in "${v:-$((${u:-$(((3 + ${u:-3}) & 3))} % 3))}" ${#a[*]} "${!r}"; do printf '<%s>\n' "$i"; done
