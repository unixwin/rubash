x='abBA'
r=x
set -- A 'ab c' a
n=1
set -- "${!r}" "${!r}" $((${#@} + (${#x}?n:n)))
printf '%s\n' "$#" "$@"
