n=1
x='Az ab'
cat <(cat <(printf '%s\n' ${v:-$(((5 & n) % 3))} ${x/#[ab]/X} $((${u:-2} * 2))))
