set -- A 'ab c' a
cat < <(printf '%s:' a"$*"R "$(($(printf %s $(((${u:-1} != ${u:-2}) & 3))) & 3))")
