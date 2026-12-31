shopt -s globstar
g='?'
x='a  B'
p='[aB]'
a=(A 'b c' a)
n=1
printf '%s:' d/**/$g.?xt "${x/$p/${n:-Z}}" $((${#a[1]} + (2 != n))) > >(cat)
