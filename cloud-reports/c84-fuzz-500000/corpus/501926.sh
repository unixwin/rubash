x='abBA'
r=x
g='?'
s=$(printf '[%s]' "${!r}" d/*/$g.txt)
printf '%s\n' "${s//a/_}"
