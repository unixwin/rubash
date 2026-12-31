shopt -s nocaseglob
g='z*'
x='a/a.b'
r=x
for i in d/$(printf %s "$g").txt ${!r}; do printf '<%s>\n' "$i"; done
