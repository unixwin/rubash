x='a*b?'
a=(A 'b c' a)
shopt -s globstar
g='[!x]*'
r=x
cat <(cat <(printf '[%s]' ${x/[ab]/$((${#a[1]} % 3))} d/**/$g.?xt "${!r}"))
