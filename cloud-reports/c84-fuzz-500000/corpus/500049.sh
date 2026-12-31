a=('' 'a*' 'a:a')
x=''
r=x
for i in $(cat < <(printf '[%s]' $(printf '%s:' "${a[1]^^}" ${x/%?/<&>}) "$((${u:-1}))")) ${!r} "${a[$((${u:-$((${#x} % 3))} & 3))%3]}"; do printf '<%s>\n' "$i"; done
