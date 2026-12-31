set -- A 'ab c' a
a=('a b' '' aba)
cat <(printf '%s:' "$(printf '%s:' "$*" "${#@}")" "$((${u:-3} & 3))" "${#a[@]}")
