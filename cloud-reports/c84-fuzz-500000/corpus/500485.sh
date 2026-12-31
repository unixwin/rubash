set -- '' 'a*' 'x y'
x='aba'
s=$(printf '<%s>\n' $@ $(((${u:-$((1 * 2))}?${u:-4}:${#x}))))
printf '%s\n' "${s//a/_}"
