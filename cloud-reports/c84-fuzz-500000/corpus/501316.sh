a=(A 'b c' a)
n=5
x='Az ab'
s=$(printf '%s\n' "${a[1]:-$((n))}" "${x/#?/<&>}")
printf '%s\n' "${s//a/_}"
