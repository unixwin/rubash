x='a b a'
a=(A 'b c' a)
r=x
set -- A 'ab c' a
for i in ${x:-$(printf '%s\n' "${a[1]/#?/}" "${!r}")} ${a[*]: $((${#@} & 3)):2}; do printf '<%s>\n' "$i"; done
