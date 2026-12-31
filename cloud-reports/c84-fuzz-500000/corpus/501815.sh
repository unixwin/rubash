shopt -s dotglob
g='a?'
n=2
a=(A 'b c' a)
x='a b a'
r=x
set -- $(printf '<%s>\n' ${v:-d/$(printf %s "$g").*} "$((((n?${u:-4}:n) ^ ${u:-5}) % 3))" "${a[@]/#a/$(((${#a[*]}?n:${#x}) & 3))}") ${!r}
printf '%s\n' "$#" "$@"
