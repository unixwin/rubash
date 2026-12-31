set -- a bb aba
x='a b a'
printf '%s\n' $((${#@} * 2)) "${x/[ab]/${n:-Z}}" "${#@}"
