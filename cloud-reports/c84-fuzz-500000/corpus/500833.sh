x='Az ab'
a=('' 'a*' 'a:a')
p='a?'
set -- a bb aba
printf '%s:' "$(cat <(printf '<%s>\n' "${x^a}" ${a[@]##$p}))" $(((3?0:${#@}) + 1)) "${#@}"
