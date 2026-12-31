set -- a bb aba
x='a*b?'
a=(A 'b c' a)
printf '[%s]' LL${@: -2}__ ${x/%?/X} $((${#a[@]} + ${#@}))
