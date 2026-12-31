a=(A 'b c' a)
set -- A 'ab c' a
n=3
x='aba'
cat <(printf '[%s]' "$(cat <(printf '<%s>\n' ${#a[1]} "$((((${#@} ^ 2)?n:${u:-2})))" "${a[*]}"))" "${a[1]/#?/}") <(printf '%s\n' "${x#[aA]?}" ${a[@]##a*} "${#x}")
