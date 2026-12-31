x='aba'
a=(A 'b c' a)
g='[ab]?'
n=5
set -- 'a b' '' ba
set -- $(printf '%s:' "${#x}" $((${#a[@]} * 2)) > >(cat)) d/$(printf %s "$g").?xt $(((n * $((${#@} & 3)))))
printf '%s\n' "$#" "$@"
