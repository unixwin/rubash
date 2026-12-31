x='a  B'
set -- a bb aba
a=(A 'b c' a)
n=1
for i in ${v:-${x: 1:2}} ${@//a/B} $((${#a[1]} - n)); do printf '<%s>\n' "$i"; done
