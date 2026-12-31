x='a:b:c'
set -- a bb aba
a=('' 'a*' 'a:a')
cat <(printf '%s\n' pre"$(printf '[%s]' ${x/#[ab]/X} "${@: -2}")"R ${a[@]/#[ab]/X})
