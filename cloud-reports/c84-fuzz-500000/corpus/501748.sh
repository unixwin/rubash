a=(A 'b c' a)
x='a/a.b'
p='?b*'
printf '%s\n' pre"$(printf '%s:' "$((${u:-2} & 3))" $((2 + 1)) "${a[@]/%[ab]/<&>}")":$# ${x/$p/} >&2
