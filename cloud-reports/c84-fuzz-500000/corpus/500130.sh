n=5
shopt -s dotglob
g='*'
cat <(printf '<%s>\n' ${w:=$(((n != 2) * 2))} d/$g.txt)
