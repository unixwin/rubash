a=('' 'a*' 'a:a')
set -- '' 'a*' 'x y'
for i in "${a[$(((2 * ${u:-2}) * 2))%3]}" "${2:-x}"; do printf '<%s>\n' "$i"; done
