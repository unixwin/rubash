set -- A 'ab c' a
x='a*b?'
g='a*'
set -- ${@: -2} "${#x}" d/$g.?xt $((${#x} * $((0))))
printf '%s\n' "$#" "$@"
