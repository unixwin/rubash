a=(A 'b c' a)
set -- '' 'a*' 'x y'
shopt -s nullglob
printf '%s:' "$((${u:-$((${u:-$((${#a[0]}))}))} + 1))" ${@//a/B} d/{a,b}**
