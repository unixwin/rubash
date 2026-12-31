set -- a bb aba
printf '%s:' "${v:-$((${#@} * 2))}" $((2 + 1))
