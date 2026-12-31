x='abBA'
set -- A 'ab c' a
printf '%s:' $(printf '[%s]' "${u:-${#x}}" "${x: 1:$((${#@} % 3))}") "$(((4 - 2) * 2))" >&2
