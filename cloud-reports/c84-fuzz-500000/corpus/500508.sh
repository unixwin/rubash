a=(ba aaa 'x y')
p='*a'
shopt -s dotglob
g='a*'
x='abBA'
printf '[%s]' "$(printf '<%s>\n' ${a[*]##$p} "$((${u:-$(((5 & ${u:-2})))} % 3))" d/$g.*)" "${x: -1:1}" > >(cat)
