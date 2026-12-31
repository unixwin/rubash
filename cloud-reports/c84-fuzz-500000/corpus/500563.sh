x='Az ab'
r=x
a=(ba aaa 'x y')
set -- a bb aba
shopt -s nullglob
s=$(printf '[%s]' "${w:=a${!r}R}" "${a[$(((${u:-2}?${#@}:${#a[@]}) * 2))%3]}" d/a**)
printf '%s\n' "${s//a/_}"
