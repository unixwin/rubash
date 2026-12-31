x='a  B'
p='a*'
g='z*'
printf '[%s]' $(printf '%s:' "${x:-$((${u:-1} & 3))}" ${x##$p} d/*/$g) ${x##*a}
