x='abBA'
r=x
n=3
set -- a bb aba
s=$(printf '%s\n' ${!r} "$((((n > ${#@})?5:1) & 3))")
printf '%s\n' "${s//a/_}"
