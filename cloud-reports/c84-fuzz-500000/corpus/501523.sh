set -- '' 'a*' 'x y'
for i in pre"${@: -2}"R "$((${#@}))"; do printf '<%s>\n' "$i"; done
