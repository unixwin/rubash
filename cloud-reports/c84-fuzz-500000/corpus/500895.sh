a=('a b' '' aba)
set -- A 'ab c' a
n=4
x='aba'
printf '[%s]' pre${a[1]@U}:$# "${@: -2}" ${a[*]/#[ab]/$(((n + ${#x})))} >&2
