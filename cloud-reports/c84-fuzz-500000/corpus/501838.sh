a=('' 'a*' 'a:a')
n=1
set -- '' 'a*' 'x y'
x='a:b:c'
r=x
for i in "${v:-$((((${#a[1]}?${#a[*]}:n) - n) + 1))}" "${2:-x}" "${!r}"; do printf '<%s>\n' "$i"; done
