a=(ba aaa 'x y')
n=3
x='Az ab'
s=$(printf '<%s>\n' pre"${a[1]^^[ab]}"R $(((n > (${u:-4} * n)) + 1)) "${#x}")
printf '%s\n' "${s//a/_}"
