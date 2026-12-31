x='a:b:c'
r=x
set -- '' 'a*' 'x y'
printf '%s\n' "${!r}" $(((${#@} + $((4 & 3)))))
