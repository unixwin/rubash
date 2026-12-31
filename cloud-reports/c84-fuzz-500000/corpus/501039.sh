a=(ba aaa 'x y')
set -- '' 'a*' 'x y'
shopt -s nullglob
cat <(cat <(printf '%s:' "${a[@]/?/$(((5 + 1) % 3))}" ${#@} d/${u:-[!b]*}.*))
