a=(A 'b c' a)
x='a/a.b'
printf '%s:' "${#a[0]}" "$(($(printf %s $(($((${#x} % 3)) % 3))) & 3))"
