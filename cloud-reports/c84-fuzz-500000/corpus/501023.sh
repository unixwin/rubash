g='?'
x='a*b?'
cat < <(printf '%s:' d/*/$g* "${x: $((5 % 3)):1}")
