shopt -s nocaseglob
g='a?'
x=''
printf '<%s>\n' d/$g ${x@U} $((${#x} - $(printf %s $((1 & 3))))) > >(cat)
