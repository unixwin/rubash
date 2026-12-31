x='aba'
r=x
n=3
set -- '' 'a*' 'x y'
a=('' 'a*' 'a:a')
s=$(printf '%s:' "$(cat <(printf '%s\n' "${x:-L${!r}R}" $((((${u:-2} != n) > (n?${#@}:${#@})) + 1)) $((${u:-$(($(printf %s $((n))) + 1))} % 3))))" d/[ab]$((${#a[0]} % 2 + 1))*)
printf '%s\n' "${s//a/_}"
