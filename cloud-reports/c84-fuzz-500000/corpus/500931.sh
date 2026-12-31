x='a  B'
set -- a bb aba
a=(A 'b c' a)
printf '%s\n' "${x/#a/}" "${x/#?/}" "$*" $((${#a[@]} * ${u:-1}))
