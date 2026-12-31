set -- a bb aba
x='aba'
shopt -s nocaseglob
n=5
printf '[%s]' "${v:-$(printf '%s:' ${2:-x} ${x/[ab]/$((${#x} * 2))})}" d/[!b]** $(((${u:-$((n))} * ${u:-3})))
