a=('' 'a*' 'a:a')
x='a b a'
r=x
for i in $(printf '<%s>\n' "${a[1]:-$((${u:-$(($(printf %s $((${#x} % 3))) % 3))} % 3))}" "${a[1]^a}") "$((${u:-1} % 3))" "${!r}"; do printf '<%s>\n' "$i"; done
