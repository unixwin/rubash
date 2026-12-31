x='a/a.b'
p='a'
g='*'
printf '[%s]' "${x/#$p/<&>}" d/*/$(printf %s "$g")*
