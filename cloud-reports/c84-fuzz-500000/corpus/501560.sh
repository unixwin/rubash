x='abBA'
a=(ba aaa 'x y')
set -- a bb aba
printf '%s\n' "${v:-pre"${x##[aA]?}"R}" ${a[$((0 % 3))%3]} "$@"
