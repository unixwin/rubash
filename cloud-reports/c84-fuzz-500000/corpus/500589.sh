a=('a b' '' aba)
x='a*b?'
r=x
printf '%s\n' a${a[*]: -1:1}R "${!r}" $((${#a[*]} + ${u:-5})) >&2
