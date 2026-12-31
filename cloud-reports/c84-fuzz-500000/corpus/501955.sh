set -- A 'ab c' a
a=('' 'a*' 'a:a')
p='[aB]'
x='abBA'
s=$(printf '%s\n' ${u:-$(printf '[%s]' ad/*/*.*R ${2:-x})} ${a[*]##$p} ${x^^[ab]})
printf '%s\n' "${s//a/_}"
