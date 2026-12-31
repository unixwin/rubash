x='a*b?'
set -- 'a b' '' ba
printf '<%s>\n' ${x//?/} "${x@Q}" $((${#@} - ${u:-1})) >&2
