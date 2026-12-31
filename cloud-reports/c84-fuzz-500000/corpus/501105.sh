set -- 'a b' '' ba
n=3
x='a:b:c'
printf '%s\n' $(printf '[%s]' "$(cat <(printf '%s\n' "$((${#@}))" d/.* d/*/a*.*))" ${#@} "${2:-x}") d/*/?$((n % 2 + 1)) "$((($(printf %s $((${#x} * 2))) | (2 < 3)) + 1))"
