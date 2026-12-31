x='abBA'
set -- a bb aba
b=(pre${x@U}:$# "${#x}" $((${#@} + ${#@})))
printf '%s\n' "${#b[@]}" "${b[@]}"
