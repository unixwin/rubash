a=(ba aaa 'x y')
p='a*'
x=''
shopt -s globstar
for i in "${v:-${a[@]/#$p/<&>}}" ${x//[ab]/<&>} d/**/*.?xt $((${#a[@]} - (${u:-5} > ${#a[1]}))); do printf '<%s>\n' "$i"; done
