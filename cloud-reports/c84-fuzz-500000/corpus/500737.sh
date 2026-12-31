shopt -s nocaseglob
n=1
a=('a b' '' aba)
x='a*b?'
r=x
printf '%s:' ${v:-$(printf '<%s>\n' d/?$(((${u:-5} & n) % 2 + 1)) "${a[$((3 * 2))%3]}" ${!r})} ${!r} "$((${#a[@]} % 3))" >&2
