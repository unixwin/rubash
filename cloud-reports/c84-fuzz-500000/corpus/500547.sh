n=2
a=(ba aaa 'x y')
set -- a bb aba
x='a b a'
printf '%s\n' $(printf '<%s>\n' "$((n & 3))" "${a[@]: 1:$(($((${#@} & 3)) + 1))}" "$((${u:-3} + 1))") ${x: 1:2}
