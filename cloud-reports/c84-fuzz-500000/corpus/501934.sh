a=(A 'b c' a)
x='a  B'
cat <(printf '[%s]' "$(cat <(printf '[%s]' ${a[1]/#a/} "${x#*a}"))" "${a[@]//[ab]/}" $((3)))
