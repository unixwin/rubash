shopt -s globstar
set -- A 'ab c' a
cat < <(printf '[%s]' "${v:-d/**/${u:-[ab]?}.*}" ${@//a/B} $((${#@} * (${u:-2} > ${u:-3}))))
