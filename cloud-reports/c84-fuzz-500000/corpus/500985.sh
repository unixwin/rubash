x='a*b?'
a=(ba aaa 'x y')
n=3
set -- 'a b' '' ba
for i in "$(printf '%s\n' "${x:+${a[@]/[ab]/}}" "${a[@]##*a}")" $(((n * $((${#@} + 1))))); do printf '<%s>\n' "$i"; done
