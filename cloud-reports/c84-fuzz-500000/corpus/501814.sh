x=''
r=x
a=('' 'a*' 'a:a')
shopt -s nullglob
set -- A 'ab c' a
printf '[%s]' "${!r}" "${#a[*]}" d/[ab]?* $((${#@} + ${#x}))
