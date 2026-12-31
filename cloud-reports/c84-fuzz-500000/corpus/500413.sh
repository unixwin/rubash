set -- '' 'a*' 'x y'
s=$(printf '%s:' "${v:-d/?[12].?xt}" ${#@} $((0 & 3)))
printf '%s\n' "${s//a/_}"
