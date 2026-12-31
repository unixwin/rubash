n=1
x='a/a.b'
shopt -s globstar
g='a?'
r=x
for i in $(printf '[%s]' $((n)) "${x/%a/X}") d/**/$g.?xt "${!r}"; do printf '<%s>\n' "$i"; done
