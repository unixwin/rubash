n=2
a=(A 'b c' a)
x='a*b?'
s=$(printf '%s\n' $((n % 3)) ${a[$(((${#x} > n) + 1))%3]})
printf '%s\n' "${s//a/_}"
