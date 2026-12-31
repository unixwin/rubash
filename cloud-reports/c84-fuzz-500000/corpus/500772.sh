a=(A 'b c' a)
p='a?'
set -- a bb aba
printf '<%s>\n' ${a[1]#$p} $((${u:-5} % 3)) "${a[*]/[ab]/$((${#@} * 2))}" >&2
