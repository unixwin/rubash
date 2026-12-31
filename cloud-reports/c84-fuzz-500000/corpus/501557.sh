shopt -s nocaseglob
g='z*'
x='a*b?'
printf '[%s]' d/$(printf %s "$g").txt "${x^^[ab]}" >&2
