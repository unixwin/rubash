g='[ab]?'
set -- '' 'a*' 'x y'
x='Az ab'
b=($(printf '%s\n' d/$(printf %s "$g").txt "${#@}") ${x} d/${u:-z?})
printf '%s\n' "${#b[@]}" "${b[@]}"
