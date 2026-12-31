shopt -s nocaseglob
g='a?'
x=''
printf '<%s>\n' $(($(printf %s $(((${u:-1} == 3) + 1))) * 2)) d/*/$(printf %s "$g") "${x/%[ab]/X}"
