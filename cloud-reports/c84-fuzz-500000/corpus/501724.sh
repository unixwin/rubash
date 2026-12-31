shopt -s nullglob
g='a?'
a=(A 'b c' a)
shopt -s dotglob
printf '<%s>\n' Ld/$(printf %s "$g").*R "${a[1],,}" d/$(printf %s "$g").* >&2
