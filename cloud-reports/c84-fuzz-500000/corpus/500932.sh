a=(ba aaa 'x y')
shopt -s nocaseglob
g='a*'
n=1
b=("$(cat <(cat <(printf '%s:' ${v:-${a[*]/%a/<&>}} $((${u:-$(((${u:-5} - 4) & 3))} & 3)))))" d/* d/$g)
(( ${#b[@]} > $((n % 3)) ))
