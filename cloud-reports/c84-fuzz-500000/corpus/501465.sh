g='a?'
a=('a b' '' aba)
n=2
x='abBA'
r=x
p='a'
cat <(printf '[%s]' d/$g.* "${a[$((n))%3]}" "${!r}") <(printf '%s\n' "${a[$((4 % 3))%3]}" "${a[@]#$p}")
