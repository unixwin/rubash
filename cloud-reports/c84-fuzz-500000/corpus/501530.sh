a=(ba aaa 'x y')
p='?b*'
x='aba'
cat <(printf '%s:' a"${a[*]/%$p/<&>}"_ "${x^^[ab]}" $((${#x} * (${u:-1} + ${#a[@]}))))
