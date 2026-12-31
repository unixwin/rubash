a=(ba aaa 'x y')
x='abBA'
r=x
cat <(printf '%s\n' ${a[1]:-$(cat <(printf '%s:' ${a[1]@Q} "${#a[1]}" ${x/#[ab]/<&>}))} "${!r}" "$(($((${u:-4} & 3)) % 3))")
