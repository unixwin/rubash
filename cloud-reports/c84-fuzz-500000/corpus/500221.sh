g='z*'
n=1
s=$(printf '[%s]' d/$g $((n + 1)))
printf '%s\n' "${s//a/_}"
