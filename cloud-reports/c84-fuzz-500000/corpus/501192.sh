x='abBA'
a=('a b' '' aba)
set -- a bb aba
cat < <(printf '<%s>\n' ${x:-${a[*]^a}} "${#@}" d/*/[ab]?.* $((${#x} * (1 != 5))))
