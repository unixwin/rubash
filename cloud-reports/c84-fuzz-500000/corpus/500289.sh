x='abBA'
a=(A 'b c' a)
n=2
cat <(printf '<%s>\n' ${x/%a/} "${#a[1]}" $((${#a[0]} - n)))
