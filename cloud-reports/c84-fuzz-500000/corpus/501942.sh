a=(A 'b c' a)
set -- a bb aba
x='a  B'
n=2
s=$(printf '<%s>\n' "$(cat <(printf '<%s>\n' ${v:-${#a[@]}} "${#@}"))" ${x: $(($(printf %s $((n))) + 1)):2} $((3 % 3)))
printf '%s\n' "${s//a/_}"
