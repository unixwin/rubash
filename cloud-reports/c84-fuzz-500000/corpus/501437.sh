shopt -s nullglob
set -- A 'ab c' a
printf '[%s]' aLd/a*$((${#@} % 2 + 1)).?xt__ ${@:1:2}
