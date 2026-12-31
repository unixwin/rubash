x='abBA'
a=(A 'b c' a)
n=5
printf '%s\n' "${x/[ab]/}" "${x@Q}" "${a[*]@U}" $((${#a[0]} * ${u:-$((n & 3))}))
