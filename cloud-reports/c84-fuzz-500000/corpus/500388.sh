x='a/a.b'
for i in "${v:-${x}}" d/*/[ab]$(((${u:-5} & ${#x}) % 2 + 1)); do printf '<%s>\n' "$i"; done
