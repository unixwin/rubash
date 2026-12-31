x='Az ab'
n=5
a=(A 'b c' a)
shopt -s nocaseglob
cat <(printf '<%s>\n' "${x:-a"${x/[ab]/X}"R}" $(((n == (4?${#a[1]}:n)) * 2)) "${x@U}") <(printf '%s:' "$((((${#x}?${#x}:${u:-5}) * (${u:-1} ^ n)) & 3))" d/[ab]$(((${u:-1} - n) % 2 + 1)).*)
