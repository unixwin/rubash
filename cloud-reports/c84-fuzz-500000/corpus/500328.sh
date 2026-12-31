x='abBA'
r=x
a=(ba aaa 'x y')
set -- '' 'a*' 'x y'
cat <(printf '%s\n' a"${!r}":$# "$(($((2)) & 3))" "${a[1]/%[ab]/${n:-Z}}") <(printf '%s\n' ${a[1]/%[ab]/${n:-Z}} "$@")
