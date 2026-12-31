x='a b a'
r=x
g='[!x]*'
for i in "${u:-pre$((1 % 3))R}" "${!r}" d/$(printf %s "$g"); do printf '<%s>\n' "$i"; done
