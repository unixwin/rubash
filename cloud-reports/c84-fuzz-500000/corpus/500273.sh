x='a  B'
set -- 'a b' '' ba
b=(${x: -1:2} "${x/%[ab]/X}" $((${#@} + $(printf %s $((4 * 2))))))
printf '%s\n' "${#b[@]}" "${b[@]}"
