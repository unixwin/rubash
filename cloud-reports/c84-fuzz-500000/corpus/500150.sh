a=('a b' '' aba)
n=2
shopt -s nocaseglob
g='?'
s=$(printf '%s\n' L${a[1]^^[ab]}_ "${a[@]: 1:$((${u:-$((n & 3))} % 3))}" d/*/$g.?xt)
printf '%s\n' "${s//a/_}"
