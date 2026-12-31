shopt -s nocaseglob
a=(ba aaa 'x y')
p='?'
n=4
x=''
cat < <(printf '%s:' $(cat <(printf '<%s>\n' $(printf '[%s]' d/${u:-{a,b}*}.txt ${a[1]#[aA]?}) "${a[1]/#?/<&>}" "${a[@]%$p}")) ${a[1]/#[ab]/$(($(printf %s $((n + 1))) * 2))} "${x/%$p/$((2 % 3))}")
