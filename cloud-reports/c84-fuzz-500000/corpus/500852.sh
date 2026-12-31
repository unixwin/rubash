set -- A 'ab c' a
a=(ba aaa 'x y')
printf '%s\n' a"$(($(($(printf %s $((${#@} * 2))) + 1)) & 3))"R "${a[@]@Q}" >&2
