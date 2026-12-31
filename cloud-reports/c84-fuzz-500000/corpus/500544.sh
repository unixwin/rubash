x='a b a'
n=4
a=(ba aaa 'x y')
printf '%s:' "$(printf '<%s>\n' d/*/${u:-[ab]?}.?xt ${x: $(((n + ${#x}) & 3)):$(((${#a[@]} < n) + 1))})" "${a[*]^^[ab]}" >&2
