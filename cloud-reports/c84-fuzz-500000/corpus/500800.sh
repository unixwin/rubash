x='a  B'
n=4
p='[aB]'
r=x
a=(A 'b c' a)
set -- 'a b' '' ba
cat <(printf '%s\n' "$(cat <(printf '[%s]' ${v:-${#x}} "$((${u:-$((${u:-1} & 3))} % 3))" "$((${u:-5} * 2))") <(printf '[%s]' "${x: $((n + 1)):2}" "${x^^}" ${x#$p}))" "${x#a*}" "${!r}") <(printf '[%s]' d/a*$(($(printf %s $((n))) % 2 + 1)).txt $((n * 2)) ${a[$(($(printf %s $((${#@} & 3))) * 2))%3]})
