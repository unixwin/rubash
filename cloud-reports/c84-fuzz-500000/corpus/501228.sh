set -- A 'ab c' a
x='abBA'
r=x
cat < <(printf '%s\n' "${@//a/B}" "${!r}" $((${#x} * (${#@} | 1))))
