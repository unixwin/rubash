a=(A 'b c' a)
shopt -s nullglob
g='[ab]?'
set -- A 'ab c' a
cat <(printf '<%s>\n' "${v:-$(cat <(printf '%s\n' "${a[$((${u:-$((0 % 3))} + 1))%3]}" d/$g.*))}" "$*")
