x='a b a'
r=x
a=(ba aaa 'x y')
shopt -s globstar
g='*'
for i in ${!r} "$((${#a[1]} % 3))" d/**/$g*; do printf '<%s>\n' "$i"; done
