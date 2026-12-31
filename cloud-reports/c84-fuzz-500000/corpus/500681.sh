x='a*b?'
r=x
shopt -s nocaseglob
g='[!x]*'
s=$(printf '%s:' "$(printf '%s:' "${!r}" "${x/#?/X}")" d/*/$g.*)
printf '%s\n' "${s//a/_}"
