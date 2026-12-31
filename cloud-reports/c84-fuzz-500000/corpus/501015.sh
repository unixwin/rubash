a=(A 'b c' a)
set -- a bb aba
x='Az ab'
s=$(printf '<%s>\n' "$(printf '%s:' "${v:-${a[@]: -1:2}}" $@)" "${x/%a/X}")
printf '%s\n' "${s//a/_}"
