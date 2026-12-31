shopt -s globstar
g='*'
for i in ${v:-d/**/$g.txt} $(($(printf %s $(($(printf %s $((${u:-5} % 3))) * 2))) % 3)); do printf '<%s>\n' "$i"; done
