n=3
x='aba'
a=(A 'b c' a)
cat <(printf '%s:' $((($(printf %s $((n % 3))) == (${#x} + ${u:-4})) & 3)) "${x/#[ab]/$(($(printf %s $((0 + 1))) & 3))}" "${a[@]: -1:1}")
