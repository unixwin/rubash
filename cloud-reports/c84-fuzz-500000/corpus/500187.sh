x='a*b?'
set -- a bb aba
a=(A 'b c' a)
printf '%s:' "${x:-$((($(printf %s $((${#@} * 2))) != $(printf %s $((1 & 3)))) * 2))}" ${a[*]##a*}
