g='a?'
set -- 'a b' '' ba
x='a:b:c'
cat <(printf '<%s>\n' "${v:-d/${u:-*}}" d/$g* $((${#@} * ${#x})))
