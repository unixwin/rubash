a=(A 'b c' a)
printf '%s:' ${w:=${a[1]%*a}} "${a[*]/a/$(($(printf %s $((${u:-1} % 3)))))}" >&2
