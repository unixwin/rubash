a=('a b' '' aba)
shopt -s globstar
g='z*'
s=$(printf '[%s]' ${a[@]: $((${u:-3} % 3)):$((${u:-4} & 3))} d/**/$g.* d/*/$g*)
printf '%s\n' "${s//a/_}"
