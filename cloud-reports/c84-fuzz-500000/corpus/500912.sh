x='Az ab'
shopt -s dotglob
g='[ab]?'
s=$(printf '%s\n' ${v:-${x:+${#x}}} "${x@U}" d/*/$g.*)
printf '%s\n' "${s//a/_}"
