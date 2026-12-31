x='a/a.b'
p='?b*'
shopt -s globstar
n=5
set -- A 'ab c' a
r=x
for i in $(printf '[%s]' "$(printf '%s\n' "${x%$p}" d/**/?$(((${#x}?0:n) % 2 + 1)).txt)" "$(($(printf %s $((${u:-$((${u:-2} % 3))} % 3))) % 3))" "${@//a/B}") "${!r}"; do printf '<%s>\n' "$i"; done
