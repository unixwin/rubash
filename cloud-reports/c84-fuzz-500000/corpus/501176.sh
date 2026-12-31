set -- a bb aba
x='Az ab'
n=1
s=$(printf '<%s>\n' ${u-${v:-${@//a/B}}} ${#x} "$((((${#@} * n) == (2 != ${u:-1})) % 3))")
printf '%s\n' "${s//a/_}"
