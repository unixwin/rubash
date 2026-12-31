x='a b a'
shopt -s dotglob
g='z*'
n=2
a=(ba aaa 'x y')
cat <(printf '<%s>\n' "$(printf '%s\n' "${x//?/X}" d/$(printf %s "$g").?xt "${x%[aA]?}")" "$((($(printf %s $((4)))?0:${u:-2})))" "$(((${u:-$((n & 3))} ^ (${#a[*]} != n)) & 3))")
