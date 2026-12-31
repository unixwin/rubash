x='a  B'
shopt -s nullglob
a=(ba aaa 'x y')
cat <(cat <(printf '[%s]' ${v:-${v:-${x: -1:2}}} d/${u:-.*}.txt "${a[$(($((${#a[1]} & 3))))%3]}"))
