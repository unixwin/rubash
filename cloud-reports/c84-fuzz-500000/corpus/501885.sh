set -- A 'ab c' a
shopt -s dotglob
x='a  B'
a=(ba aaa 'x y')
p='[aB]'
printf '<%s>\n' "$(printf '[%s]' "${#@}" d/z?* "${x%%[aA]?}")" "${a[1]##$p}"
