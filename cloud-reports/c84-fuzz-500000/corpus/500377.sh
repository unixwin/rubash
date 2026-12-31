a=('a b' '' aba)
shopt -s nocaseglob
g='?'
for i in ${v:-${a[@]: $(((${u:-3}?${u:-4}:${u:-5}))):2}} d/*/$g.?xt; do printf '<%s>\n' "$i"; done
