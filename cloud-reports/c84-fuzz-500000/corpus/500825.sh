g='?'
x='aba'
r=x
cat <(cat <(printf '[%s]' d/$(printf %s "$g").* "${!r}" ${x/a/<&>}))
