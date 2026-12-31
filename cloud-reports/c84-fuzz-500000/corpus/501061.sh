g='z*'
x='a  B'
s=$(printf '[%s]' d/$g.txt "${x: -1:2}" ${x/a/X})
printf '%s\n' "${s//a/_}"
