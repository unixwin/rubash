set -- a bb aba
a=('a b' '' aba)
for i in ${2:-x} "${#a[0]}" $((${#a[@]} - (${u:-5}?${u:-3}:${#@}))); do printf '<%s>\n' "$i"; done
