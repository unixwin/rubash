a=(ba aaa 'x y')
x='a*b?'
n=3
b=("${#a[1]}" ${x%[aA]?} $((${#x} * $(printf %s $((n & 3))))))
printf '%s\n' "${#b[@]}" "${b[@]}"
