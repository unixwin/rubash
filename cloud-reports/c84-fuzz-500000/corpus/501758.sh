set -- '' 'a*' 'x y'
s=$(printf '%s:' "${@//a/B}" "$((${#@} % 3))")
printf '%s\n' "${s//a/_}"
