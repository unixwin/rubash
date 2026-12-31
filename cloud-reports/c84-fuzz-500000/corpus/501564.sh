x='aba'
r=x
a=('a b' '' aba)
set -- a bb aba
printf '%s:' "${!r}" "${x/%?/X}" $((${#a[@]} * (${#@}?${u:-5}:${#@})))
