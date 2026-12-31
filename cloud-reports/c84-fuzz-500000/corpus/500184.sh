shopt -s nullglob
g='z*'
a=('a b' '' aba)
for i in Ld/*/$(printf %s "$g")*R ${a[@]/a/}; do printf '<%s>\n' "$i"; done
