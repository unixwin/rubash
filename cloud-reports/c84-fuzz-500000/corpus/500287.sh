g='[ab]?'
shopt -s dotglob
for i in d/$(printf %s "$g")* d/*/**; do printf '<%s>\n' "$i"; done
