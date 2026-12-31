set -- A 'ab c' a
shopt -s nocaseglob
g='a*'
a=('a b' '' aba)
for i in "$(cat <(printf '[%s]' "$(printf '[%s]' "$*" d/$g.txt)" "$(((1 > (${u:-3} == ${u:-3})) & 3))"))" "${a[@]^^}"; do printf '<%s>\n' "$i"; done
