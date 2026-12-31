x='aba'
shopt -s globstar
g='a?'
shopt -s nullglob
set -- a bb aba
printf '%s:' "${x^^[ab]}" d/**/$g.?xt d/[ab]?.* $((${#@} * $((0 * 2)))) > >(cat)
