a=('' 'a*' 'a:a')
for i in "${#a[1]}" "${a[$((${u:-2} + 1))%3]}"; do printf '<%s>\n' "$i"; done
