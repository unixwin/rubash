shopt -s nocaseglob
x='aba'
p='?'
printf '[%s]' d/*/?$((0 % 2 + 1)).txt "${x/$p/<&>}" > >(cat)
