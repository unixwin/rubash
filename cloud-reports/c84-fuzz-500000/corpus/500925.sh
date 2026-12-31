n=3
x='a*b?'
p='[aB]'
a=(A 'b c' a)
s=$(printf '<%s>\n' $(((${u:-4}?n:n) & 3)) "${x#$p}" "${a[1],,}")
printf '%s\n' "${s//a/_}"
