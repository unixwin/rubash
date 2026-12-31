a=(ba aaa 'x y')
x=''
g='a?'
cat <(printf '%s\n' "$(cat <(printf '<%s>\n' $(cat <(printf '%s\n' "${a[@]@Q}" "${a[$(((3 == ${#x})))%3]}")) d/$(printf %s "$g").txt))" ${a[*]: $(((4 & ${u:-1}) % 3)):2})
