x='a*b?'
p='?'
set -- a bb aba
n=1
s=$(printf '%s\n' ${v:-${x/$p/}} d/a*$((${#@} % 2 + 1))* "$((n & 3))")
printf '%s\n' "${s//a/_}"
