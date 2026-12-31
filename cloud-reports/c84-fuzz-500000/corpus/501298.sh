x='Az ab'
r=x
set -- '' 'a*' 'x y'
a=(A 'b c' a)
shopt -s globstar
shopt -s dotglob
g='*'
cat <(printf '<%s>\n' "$(printf '%s\n' ${v:-${!r}} $(($(((3?${#@}:${#a[*]}) % 3)) & 3)))" d/**/${u:-a*}.txt d/$g.txt) <(printf '%s\n' "${a[1]##[aA]?}" ${a[@]})
