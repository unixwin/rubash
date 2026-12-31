shopt -s globstar
g='*'
a=(ba aaa 'x y')
printf '<%s>\n' ${v:-$(printf '%s:' pred/**/$g.txt_ "${a[*]#[aA]?}")} d/[!b]*.txt
