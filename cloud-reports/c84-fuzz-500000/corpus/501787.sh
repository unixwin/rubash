set -- A 'ab c' a
x='aba'
cat <(printf '[%s]' "${@//a/B}" "${#x}" $((${#x} * 2)))
