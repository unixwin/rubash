a=('' 'a*' 'a:a')
shopt -s nullglob
g='*'
x='a*b?'
r=x
printf '%s:' "$(printf '<%s>\n' "${#a[1]}" "${a[@]: $(($((2 & 3)) & 3)):2}")" d/$(printf %s "$g").* "${!r}" >&2
