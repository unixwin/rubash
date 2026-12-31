g='a?'
shopt -s nocaseglob
printf '[%s]' d/*/$(printf %s "$g").txt d/*/${u:-*} > >(cat)
