a=(A 'b c' a)
n=4
x=''
r=x
printf '<%s>\n' "${a[$(($((n * 2)) + 1))%3]}" ${!r} d/{a,b}*.?xt > >(cat)
