x='abBA'
r=x
a=(A 'b c' a)
set -- A 'ab c' a
n=2
printf '<%s>\n' "${!r}" ${a[*]/#?/<&>} "${a[@]%%[aA]?}" $((${#@} + (${u:-1}?${#a[*]}:n)))
