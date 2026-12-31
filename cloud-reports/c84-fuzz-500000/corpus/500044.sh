x='Az ab'
shopt -s nocaseglob
g='a?'
a=(A 'b c' a)
cat <(cat <(printf '%s:' "$((((2?3:2) != $(printf %s $((${#x} % 3)))) % 3))" d/$g.* "${a[$((${u:-4} & 3))%3]}"))
