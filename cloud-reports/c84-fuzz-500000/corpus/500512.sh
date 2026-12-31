set -- A 'ab c' a
shopt -s nullglob
printf '[%s]' "${@:1:2}" d/?$((${u:-5} % 2 + 1))*
