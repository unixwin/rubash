a=(A 'b c' a)
n=4
x='a:b:c'
r=x
printf '%s:' "${a[$((n % 3))%3]}" "${!r}"
