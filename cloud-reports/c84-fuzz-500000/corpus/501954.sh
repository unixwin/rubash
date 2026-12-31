set -- A 'ab c' a
a=('' 'a*' 'a:a')
x='a:b:c'
p='?b*'
n=5
for i in "${#@}" "${a[*]/#[ab]/X}" ${x/$p/X} $((${#x} - n)); do printf '<%s>\n' "$i"; done
