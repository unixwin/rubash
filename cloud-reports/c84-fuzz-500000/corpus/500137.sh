x='a:b:c'
shopt -s nocaseglob
g='?'
r=x
printf '[%s]' $(cat <(printf '<%s>\n' "${x%*a}" d/?[12] d/$g.txt)) ${!r} d/${u:-a' '*}.txt >&2
