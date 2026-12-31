shopt -s dotglob
g='[ab]?'
set -- '' 'a*' 'x y'
a=('a b' '' aba)
p='*a'
printf '<%s>\n' "${v:-$(cat <(printf '%s\n' d/$g.?xt $*))}" "${a[@]//$p/<&>}" > >(cat)
