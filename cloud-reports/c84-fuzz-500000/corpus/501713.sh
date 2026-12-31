set -- '' 'a*' 'x y'
x='a:b:c'
r=x
printf '%s\n' $* $(((5 & 5) * 2)) "${!r}"
