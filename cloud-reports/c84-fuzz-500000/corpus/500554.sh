x='a b a'
r=x
shopt -s globstar
a=(A 'b c' a)
printf '<%s>\n' pre"${w:=${!r}}"R d/**/a** $((${#a[*]} + $((${u:-4} * 2))))
