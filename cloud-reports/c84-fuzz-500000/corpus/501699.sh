set -- 'a b' '' ba
s=$(printf '%s:' "${@//a/B}" ${#@})
printf '%s\n' "${s//a/_}"
