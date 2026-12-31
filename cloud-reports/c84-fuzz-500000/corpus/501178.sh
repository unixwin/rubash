set -- A 'ab c' a
x='abBA'
p='a'
a=(A 'b c' a)
n=2
printf '%s:' ${2:-x} "${x%%$p}" "$(((${u:-$((${#a[1]} + 1))}?${u:-3}:n) % 3))"
