a=('a b' '' aba)
x='Az ab'
n=1
cat <(printf '[%s]' a"${a[@]/[ab]/<&>}":$# "${x: $(((n + n) * 2)):1}")
