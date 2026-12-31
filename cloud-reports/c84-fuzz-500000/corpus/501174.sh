shopt -s nocaseglob
g='a*'
a=('' 'a*' 'a:a')
cat <(printf '<%s>\n' d/$(printf %s "$g").* "${a[$((${u:-1}))%3]}" "${a[1]^^}")
