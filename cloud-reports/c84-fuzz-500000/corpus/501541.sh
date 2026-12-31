x=''
shopt -s nullglob
g='a*'
a=(A 'b c' a)
n=1
cat <(printf '%s\n' "${x: 1:1}" d/$g.* $((${#a[@]} + $(printf %s $((n * 2))))))
