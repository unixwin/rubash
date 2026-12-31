set -- a bb aba
printf '%s:' ${@: -2} ${#@} $((${u:-3} & 3))
