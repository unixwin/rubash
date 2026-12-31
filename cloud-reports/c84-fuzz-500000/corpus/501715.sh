x='Az ab'
set -- a bb aba
a=('a b' '' aba)
s=$(printf '<%s>\n' "${u:-${x/#?/X}}" "$@" "${a[*]/#[ab]/$(($((${u:-5} + 1)) * 2))}")
printf '%s\n' "${s//a/_}"
