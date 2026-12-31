set -- '' 'a*' 'x y'
x='aba'
printf '%s:' $* ${x@U} ${x/?/<&>} $((${#x} * 0)) >&2
