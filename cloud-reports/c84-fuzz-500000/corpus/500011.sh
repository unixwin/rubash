x='a*b?'
r=x
set -- A 'ab c' a
a=('' 'a*' 'a:a')
for i in "${v:-pre${x^^[ab]}:$#}" "${!r}" $((${#@} - (${u:-1}?${u:-3}:${#a[@]}))); do printf '<%s>\n' "$i"; done
