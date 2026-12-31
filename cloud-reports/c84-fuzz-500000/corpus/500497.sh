a=('a b' '' aba)
p='?b*'
shopt -s dotglob
g='z*'
set -- $(cat <(cat <(printf '%s:' L${a[*]/#$p/$((${#a[0]} & 3))}R d/$g.?xt "${a[*]##[aA]?}"))) ${a[1]: $(((${u:-2} - 5))):2}
printf '%s\n' "$#" "$@"
