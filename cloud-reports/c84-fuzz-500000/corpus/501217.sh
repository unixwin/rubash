n=4
shopt -s dotglob
g='a?'
printf '%s:' "$((($(printf %s $((4 + 1))) != (n | ${u:-5})) % 3))" d/$g.* d/[ab]?.* > >(cat)
