x='a:b:c'
a=('' 'a*' 'a:a')
set -- A 'ab c' a
for i in ${x: 1:$(((${#x}?${u:-3}:${#a[0]}) & 3))} "$(((${#@}?3:5) + 1))"; do printf '<%s>\n' "$i"; done
