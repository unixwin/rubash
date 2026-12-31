x='abBA'
p='a?'
r=x
a=(A 'b c' a)
printf '%s:' "$(cat <(printf '[%s]' "${#x}" "${x%$p}" "${!r}"))" $(((1 ^ $(printf %s $((${#a[1]} + 1)))) + 1)) > >(cat)
