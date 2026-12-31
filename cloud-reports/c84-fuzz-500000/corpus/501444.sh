x='a  B'
r=x
set -- a bb aba
p='[aB]'
cat <(cat <(printf '%s:' "${!r}" "$*" ${x/#$p/X} $((${#@} + 5))))
