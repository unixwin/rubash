a=(ba aaa 'x y')
x='a b a'
n=2
s=$(printf '%s\n' ${a[$((${u:-5} & 3))%3]} "${x^^[ab]}" "$((($((${u:-2})) ^ (n == n)) & 3))")
printf '%s\n' "${s//a/_}"
