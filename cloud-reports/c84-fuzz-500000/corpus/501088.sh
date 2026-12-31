x='abBA'
n=2
a=(A 'b c' a)
p='?b*'
g='*'
shopt -s nullglob
printf '[%s]' $(cat <(printf '%s:' "$(cat <(printf '%s:' $(cat <(printf '%s\n' "${x/%?/$(($((n % 3)) & 3))}" "${a[1]/#[ab]/$((n & 3))}" "${x/[ab]/X}")) ${a[@]%%$p} "$((2))"))" d/*/$(printf %s "$g").txt) <(printf '<%s>\n' "${a[@]%%*a}" "${a[*]/[ab]/X}" d/$g.?xt)) $((n))
