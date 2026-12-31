a=(A 'b c' a)
x='a  B'
p='a'
r=x
for i in "$(printf '%s\n' ${a[1]:-${x/%[ab]/}} "${a[1]/%$p/<&>}")" "${!r}" "${#a[@]}"; do printf '<%s>\n' "$i"; done
