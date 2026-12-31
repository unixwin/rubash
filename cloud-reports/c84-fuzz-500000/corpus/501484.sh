set -- '' 'a*' 'x y'
g='z*'
for i in $((${#@})) d/$g.*; do printf '<%s>\n' "$i"; done
