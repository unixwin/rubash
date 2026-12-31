a=('a b' '' aba)
x='a*b?'
set -- a bb aba
cat < <(printf '<%s>\n' "${v:-${a[@]%%*a}}" "${#a[@]}" $((${#x} * ${#@})))
