x='a:b:c'
n=5
a=('a b' '' aba)
for i in ${x: $(($((n & 3)))):1} "${a[@]/%?/<&>}" "$((2 + 1))"; do printf '<%s>\n' "$i"; done
