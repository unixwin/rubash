x='a b a'
a=(ba aaa 'x y')
shopt -s nocaseglob
g='?'
n=5
cat <(printf '%s:' a${x: $(((${#a[0]} - ${#a[0]}) & 3)):$((${#a[*]}))}R d/$g* "$((${u:-$(((n > n) * 2))}))")
