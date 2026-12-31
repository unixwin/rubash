x='a/a.b'
r=x
n=4
printf '%s\n' ${x%%[aA]?} ${!r} $((${#x} * (n - n)))
