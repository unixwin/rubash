x='Az ab'
r=x
g='[!x]*'
set -- a bb aba
for i in "${v:-${u:-d/${u:-.*}.*}}" ${!r} d/$g.* $((${#@} + (${u:-3} - ${u:-3}))); do printf '<%s>\n' "$i"; done
