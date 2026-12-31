g='[ab]?'
shopt -s globstar
n=5
printf '<%s>\n' "$(printf '[%s]' "$(printf '%s:' "${u:-$(($(printf %s $(((4 == 1) * 2)))))}" d/$g.txt)" d/*/$g.?xt > >(cat))" d/**/.*.txt $((((${u:-4} < n) * n) & 3))
