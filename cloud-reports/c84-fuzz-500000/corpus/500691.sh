a=('a b' '' aba)
set -- a bb aba
printf '<%s>\n' "${a[$((${#@}))%3]}" "${@: -2}"
