a=(A 'b c' a)
set -- a bb aba
printf '%s:' "${u:-${a[@]@U}}" ${@: -2} $((${#a[@]} * ${#@}))
