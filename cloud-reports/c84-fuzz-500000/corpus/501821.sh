x='a  B'
n=5
shopt -s nullglob
g='?'
a=(A 'b c' a)
printf '[%s]' ${x:-$((n + 1))} d/*/$g.txt ${#a[*]} >&2
