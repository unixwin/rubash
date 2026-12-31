shopt -s dotglob
g='[ab]?'
x='aba'
r=x
for i in d/$(printf %s "$g").?xt "${!r}"; do printf '<%s>\n' "$i"; done
