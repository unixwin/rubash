set -- a bb aba
x='a*b?'
a=('' 'a*' 'a:a')
cat <(cat <(printf '%s:' "${v:-${@: -2}}" "${x,,}" ${a[@]//[ab]/X} $((${#a[@]} * $(printf %s $((${u:-1} % 3)))))))
