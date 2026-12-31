shopt -s dotglob
g='*'
x='a:b:c'
n=3
printf '%s\n' d/$g.txt ${x@Q} "$((n + 1))"
