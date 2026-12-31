a=('' 'a*' 'a:a')
set -- '' 'a*' 'x y'
shopt -s nullglob
g='z*'
printf '<%s>\n' "${a[1]:-$*}" d/$(printf %s "$g").?xt > >(cat)
