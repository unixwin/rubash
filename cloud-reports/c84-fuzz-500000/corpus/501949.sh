x='a:b:c'
a=('a b' '' aba)
p='*a'
cat <(printf '%s:' ${x//[ab]/} "${a[1]/$p/$(($(printf %s $((1 & 3))) + 1))}" "${a[1]#*a}")
