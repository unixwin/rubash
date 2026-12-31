set -- A 'ab c' a
x='abBA'
cat <(cat <(printf '%s:' ${#@} "$((($(printf %s $((${u:-5} & 3)))?${#x}:1)))" "${x#a*}"))
