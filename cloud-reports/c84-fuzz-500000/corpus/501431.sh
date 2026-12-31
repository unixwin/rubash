g='z*'
shopt -s nullglob
s=$(printf '%s:' d/$g d/$g.* d/*/$g.txt)
printf '%s\n' "${s//a/_}"
