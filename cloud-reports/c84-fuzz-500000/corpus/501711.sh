x='a  B'
g='a?'
set -- A 'ab c' a
cat < <(printf '<%s>\n' "$(printf '<%s>\n' ${x@U} d/*/$g "${@: -2}")" "$((($(printf %s $((5 * 2))) - (3 | ${u:-5})) & 3))")
