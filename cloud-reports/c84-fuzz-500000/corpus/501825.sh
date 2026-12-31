shopt -s nullglob
g='z*'
x='Az ab'
r=x
cat <(cat <(printf '%s:' "$(printf '<%s>\n' d/$(printf %s "$g")* "${!r}")" d/$(printf %s "$g")*))
