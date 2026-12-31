shopt -s nocaseglob
g='[ab]?'
set -- a bb aba
cat <(printf '<%s>\n' d/$g.txt $@ "$(($(printf %s $((${u:-$((3 * 2))} + 1))) & 3))")
