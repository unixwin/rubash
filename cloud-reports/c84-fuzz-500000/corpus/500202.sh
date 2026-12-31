a=(A 'b c' a)
x='a:b:c'
r=x
printf '%s\n' "${a[@]: -1:2}" $((0 % 3)) "${!r}" >&2
