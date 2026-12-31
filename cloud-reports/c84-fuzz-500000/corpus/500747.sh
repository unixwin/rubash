shopt -s nullglob
g='a?'
a=('' 'a*' 'a:a')
n=5
printf '%s:' d/$g.* "${a[$((${u:-5}))%3]}" "$((((4?${#a[1]}:${#a[1]})?n:3) * 2))" > >(cat)
