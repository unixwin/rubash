a=('a b' '' aba)
set -- '' 'a*' 'x y'
n=1
shopt -s globstar
x='Az ab'
cat <(printf '%s:' "${a[1]:-${v:-$(printf '<%s>\n' "$@" ${a[$(((3?2:n) + 1))%3]} d/**/${u:-.*}.*)}}" ${x#[aA]?} $((3 * 2)))
