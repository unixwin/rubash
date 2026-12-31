a=('' 'a*' 'a:a')
shopt -s globstar
set -- a bb aba
for i in "${a[*]/#[ab]/X}" d/**/[ab]?* "${a[$((${#@} & 3))%3]}"; do printf '<%s>\n' "$i"; done
