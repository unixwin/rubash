shopt -s dotglob
n=3
x='abBA'
p='?b*'
printf '<%s>\n' "${u-${w:=d/[ab]$((n % 2 + 1)).?xt}}" ${x/%?/<&>} ${x/%$p/} > >(cat)
