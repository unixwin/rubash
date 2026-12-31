shopt -s nullglob
x='a b a'
a=('a b' '' aba)
for i in d/[ab]$((${u:-3} % 2 + 1)).* "${x@Q}" "$(($(($(printf %s $((${#a[1]})))))))"; do printf '<%s>\n' "$i"; done
