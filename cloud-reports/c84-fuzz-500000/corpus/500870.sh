shopt -s globstar
g='z*'
a=(ba aaa 'x y')
printf '[%s]' d/**/$g.* d/*/a' '*.txt ${a[@]%%[aA]?} $((${#a[1]} + 2)) >&2
