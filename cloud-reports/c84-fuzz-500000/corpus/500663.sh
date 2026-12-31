shopt -s globstar
g='*'
for i in d/**/?[12] d/$(printf %s "$g").txt; do printf '<%s>\n' "$i"; done
