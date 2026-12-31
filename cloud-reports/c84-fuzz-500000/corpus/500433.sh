x=''
shopt -s nullglob
a=('' 'a*' 'a:a')
s=$(printf '<%s>\n' "${v:-${u-${x: 1:$(($(printf %s $((4 & 3)))))}}}" d/a*$(($((${#x} * 2)) % 2 + 1)).?xt $(($(((1 + ${#a[*]}) * 2)) % 3)))
printf '%s\n' "${s//a/_}"
