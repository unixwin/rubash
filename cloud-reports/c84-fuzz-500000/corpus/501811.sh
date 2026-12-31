g='*'
n=1
a=('a b' '' aba)
p='?b*'
printf '[%s]' d/$g.txt $((n & 3)) "${a[1]/%$p/$(((n?n:1) + 1))}" > >(cat)
