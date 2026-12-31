a=('' 'a*' 'a:a')
set -- a bb aba
printf '%s\n' $(cat <(printf '[%s]' "${a[$(((${#@} > ${#a[1]}) & 3))%3]}" ${a[@]#*a})) d/${u:-{a,b}*} >&2
