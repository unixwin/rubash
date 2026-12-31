shopt -s nullglob
g='z*'
a=(ba aaa 'x y')
printf '[%s]' d/$(printf %s "$g").?xt "${a[1]/#?/X}" >&2
