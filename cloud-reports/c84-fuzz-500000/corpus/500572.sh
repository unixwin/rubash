shopt -s nocaseglob
g='a*'
a=('a b' '' aba)
x='a/a.b'
p='a'
n=4
b=(${v:-$(cat <(printf '%s:' d/$g.* $((${#a[1]} % 3)) "${x%$p}"))} "${a[*]%%[aA]?}" ${a[@]##[aA]?})
(( ${#b[@]} > $((n + 1)) ))
