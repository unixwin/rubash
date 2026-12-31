x='a*b?'
r=x
shopt -s nocaseglob
g='[ab]?'
set -- a bb aba
printf '%s:' $(cat <(printf '[%s]' "${!r}" d/*/$(printf %s "$g").?xt)) "${x#*a}" ${#@}
