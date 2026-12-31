g='[ab]?'
x='aba'
a=(A 'b c' a)
s=$(printf '%s\n' $(printf '[%s]' "$(cat <(printf '%s:' d/$g* "$(($(($(printf %s $((4 % 3))) + 1)) % 3))"))" ${x/%a/${n:-Z}}) "${#a[1]}")
printf '%s\n' "${s//a/_}"
