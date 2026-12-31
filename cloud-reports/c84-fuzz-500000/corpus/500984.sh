n=3
shopt -s nocaseglob
g='a?'
s=$(printf '[%s]' $((3 % 3)) $(((n?${u:-3}:${u:-5}) % 3)) d/$g*)
printf '%s\n' "${s//a/_}"
