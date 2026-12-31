x='a  B'
r=x
set -- a bb aba
s=$(printf '<%s>\n' "$(printf '%s:' "${!r}" ${x@Q} $((((5 != ${u:-2})?${#x}:${u:-1}) % 3)) > >(cat))" ${#@})
printf '%s\n' "${s//a/_}"
