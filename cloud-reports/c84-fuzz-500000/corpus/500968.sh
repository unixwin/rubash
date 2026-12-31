g='*'
a=('a b' '' aba)
set -- '' 'a*' 'x y'
cat <(printf '[%s]' ad/*/$(printf %s "$g")*R "${#a[1]}" "${a[@]: 1:1}") <(printf '<%s>\n' "$((${#a[0]}))" "${#@}")
