x='abBA'
r=x
for i in d/?$((2 % 2 + 1)).* "${!r}" "${x##a*}"; do printf '<%s>\n' "$i"; done
