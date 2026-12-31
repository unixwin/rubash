shopt -s nocaseglob
g='[!x]*'
n=5
cat <(printf '<%s>\n' d/$g.* "$((($(printf %s $((n * 2))) | ${u:-$((4))}) % 3))")
