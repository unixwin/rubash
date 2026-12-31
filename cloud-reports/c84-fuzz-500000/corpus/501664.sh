set -- '' 'a*' 'x y'
a=('' 'a*' 'a:a')
n=4
x='aba'
for i in "${u:-$(cat <(printf '%s:' $((${u:-1} * 2)) $((${#@} * 2))) <(printf '%s\n' "${a[1]/#?/X}" "$((n * 2))" ${x/#[ab]/<&>}))}" "$((4 * 2))"; do printf '<%s>\n' "$i"; done
