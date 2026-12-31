set -- '' 'a*' 'x y'
x='a*b?'
r=x
cat <(cat <(printf '[%s]' "$((0 & 3))" "${#@}" ${!r}))
