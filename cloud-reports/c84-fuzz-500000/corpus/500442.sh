x='abBA'
a=('a b' '' aba)
n=2
set -- a bb aba
s=$(printf '%s:' "$(printf '<%s>\n' "$(printf '%s:' ${x^a} "${x: -1:2}")" "${a[@]: $((4 + 1)):$(((n?${u:-3}:${#a[1]}) & 3))}")" ${@: -2})
printf '%s\n' "${s//a/_}"
