a=(A 'b c' a)
shopt -s globstar
g='?'
printf '%s:' "${a[@]%*a}" d/**/$(printf %s "$g").* "${#a[*]}"
