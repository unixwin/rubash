shopt -s nullglob
a=(A 'b c' a)
n=3
cat <(cat <(printf '[%s]' ad/${u:-[ab]?}:$# "${a[@]/#?/}" "${a[1]/%?/$(((${#a[0]} != n) * 2))}"))
