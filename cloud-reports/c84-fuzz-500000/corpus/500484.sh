a=('a b' '' aba)
n=2
shopt -s nullglob
g='a*'
printf '%s\n' "$(printf '%s\n' "${#a[@]}" "${a[$(((n?n:n) * 2))%3]}")" "${#a[@]}" d/$(printf %s "$g") >&2
