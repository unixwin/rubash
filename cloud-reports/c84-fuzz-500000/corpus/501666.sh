x=''
set -- '' 'a*' 'x y'
printf '%s:' "${x/#[ab]/${n:-Z}}" "$((${#x}))" ${2:-x} > >(cat)
