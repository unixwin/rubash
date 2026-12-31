a=(ba aaa 'x y')
shopt -s globstar
g='a?'
x='a/a.b'
cat <(printf '[%s]' $(printf '%s:' "${a[@]^^}" d/**/$(printf %s "$g").txt) ${x: 1:2}) <(printf '%s\n' "$((($((2))?3:${#a[*]})))" "${x: -1:2}")
