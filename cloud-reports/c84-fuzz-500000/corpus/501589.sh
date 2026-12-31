a=('a b' '' aba)
for i in d/{a,b}*.* ${a[1]/a/} $((${#a[1]} - (${u:-5} != 0))); do printf '<%s>\n' "$i"; done
