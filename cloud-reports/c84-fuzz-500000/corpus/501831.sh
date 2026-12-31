set -- A 'ab c' a
x='aba'
printf '%s:' "${@//a/B}" "${x/[ab]/X}" $((${#x} * ${u:-$((5 & 3))}))
