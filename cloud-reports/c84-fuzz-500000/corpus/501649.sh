g='[ab]?'
set -- A 'ab c' a
printf '[%s]' d/$g.?xt "$(($((${u:-$((${#@} & 3))} + 1)) + 1))"
