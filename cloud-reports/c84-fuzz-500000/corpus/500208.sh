a=(A 'b c' a)
x='Az ab'
s=$(printf '<%s>\n' d/[ab]?.* d/?$((${u:-$((${#a[1]} & 3))} % 2 + 1)).?xt ${x/[ab]/${n:-Z}})
printf '%s\n' "${s//a/_}"
