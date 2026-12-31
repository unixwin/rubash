a=(ba aaa 'x y')
x='aba'
n=4
b=(${v:-${a[1]^^[ab]}} ${x^a} $((n * 2)))
printf '%s\n' "${#b[@]}" "${b[@]}"
