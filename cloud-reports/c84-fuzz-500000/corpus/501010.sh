g='*'
x='a  B'
a=(A 'b c' a)
n=5
cat <(cat <(printf '[%s]' d/$g ${x^^} $((${#a[0]} * n))))
