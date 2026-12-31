a=('a b' '' aba)
p='?'
g='a*'
s=$(printf '<%s>\n' "$(printf '%s\n' "${a[*]^a}" ${a[1]%$p})" "$((${u:-$((${#a[*]} % 3))}))" d/*/$(printf %s "$g").?xt)
printf '%s\n' "${s//a/_}"
