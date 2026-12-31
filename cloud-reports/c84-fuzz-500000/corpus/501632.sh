x='a:b:c'
r=x
a=(A 'b c' a)
shopt -s nullglob
cat <(printf '[%s]' "$(printf '<%s>\n' "$(($(printf %s $(($(printf %s $((1 % 3)))))) + 1))" "${!r}")" "${a[1],,}" ${a[1]/a/}) <(printf '%s:' "${!r}" d/[ab]$((${u:-4} % 2 + 1)).*)
