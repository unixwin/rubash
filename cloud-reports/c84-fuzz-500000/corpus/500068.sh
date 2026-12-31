set -- 'a b' '' ba
a=('a b' '' aba)
printf '%s:' "$(cat <(printf '[%s]' "${2:-x}" "${a[@]%%*a}"))" ${a[1]/#[ab]/<&>} ${a[$((5 & 3))%3]} >&2
