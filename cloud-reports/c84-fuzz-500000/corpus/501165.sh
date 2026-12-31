a=(A 'b c' a)
set -- '' 'a*' 'x y'
s=$(printf '<%s>\n' "$(printf '%s:' "${#a[0]}" ${2:-x})" ${a[1]: 1:1})
printf '%s\n' "${s//a/_}"
