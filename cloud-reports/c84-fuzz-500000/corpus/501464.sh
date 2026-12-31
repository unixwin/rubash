set -- '' 'a*' 'x y'
printf '%s\n' L$((${u:-2} + 1))R "${@: -2}" "${@//a/B}" > >(cat)
