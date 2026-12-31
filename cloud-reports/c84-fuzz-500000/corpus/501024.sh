x='Az ab'
n=3
set -- '' 'a*' 'x y'
a=(ba aaa 'x y')
printf '%s\n' "${x:+Ld/a*$(((5?n:${#@}) % 2 + 1)):$#}" "$(($(printf %s $((${#a[0]} % 3))) % 3))"
