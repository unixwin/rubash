a=(ba aaa 'x y')
x='a  B'
printf '[%s]' "$(($(printf %s $((3 & 3))) * 2))" ${a[@]@U} "${x: 1:1}" >&2
