shopt -s nocaseglob
g='*'
cat <(printf '<%s>\n' ${v:-${w:=$((4))}} "$(($(printf %s $(($(printf %s $((${u:-4})))))) % 3))") <(printf '<%s>\n' d/$(printf %s "$g").txt d/$(printf %s "$g"))
