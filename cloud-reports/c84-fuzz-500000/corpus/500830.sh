shopt -s globstar
g='*'
for i in d/**/$g.?xt "$(((${u:-1} < (${u:-2} < ${u:-3})) + 1))"; do printf '<%s>\n' "$i"; done
