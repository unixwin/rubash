set -- a bb aba
a=(A 'b c' a)
x='a:b:c'
printf '%s:' "${v:-$((${#@}))}" "${a[*]%[aA]?}" "${x^^}" >&2
