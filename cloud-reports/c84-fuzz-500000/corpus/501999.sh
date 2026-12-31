shopt -s nullglob
g='[ab]?'
a=(A 'b c' a)
printf '%s:' d/$(printf %s "$g").txt "${a[1]@Q}" > >(cat)
