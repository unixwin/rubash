a=('' 'a*' 'a:a')
shopt -s nullglob
x='Az ab'
r=x
for i in "$(printf '%s\n' "${a[@]/%a/${n:-Z}}" d/?$((${#a[@]} % 2 + 1))* ${!r})" "$(($(printf %s $((${#a[1]} * 2)))))" "$(($(printf %s $((${u:-2} % 3))) % 3))"; do printf '<%s>\n' "$i"; done
