shopt -s nocaseglob
g='*'
shopt -s nullglob
a=(A 'b c' a)
cat <(cat <(printf '%s\n' "${w:=d/$g*}" d/a* d/${u:-{a,b}*}.* $((${#a[*]} + (${#a[0]} == 4)))))
