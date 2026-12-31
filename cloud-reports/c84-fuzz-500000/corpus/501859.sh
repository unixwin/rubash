a=('a b' '' aba)
g='[!x]*'
p='a*'
s=$(printf '%s\n' "${#a[*]}" d/$(printf %s "$g").* "${a[*]//$p/<&>}")
printf '%s\n' "${s//a/_}"
