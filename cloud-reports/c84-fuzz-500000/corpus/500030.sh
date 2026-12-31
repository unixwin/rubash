set -- A 'ab c' a
cat <(printf '[%s]' ${#@} "$((${u:-5} & 3))")
