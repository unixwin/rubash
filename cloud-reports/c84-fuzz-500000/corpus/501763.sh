a=('a b' '' aba)
printf '<%s>\n' $(printf '%s\n' "${a[1]}" "${#a[0]}") "${#a[*]}"
