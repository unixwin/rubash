x='abBA'
r=x
a=(A 'b c' a)
cat <(printf '%s\n' "${!r}" "${#a[0]}" $((${#a[0]} - (4 ^ 0))))
