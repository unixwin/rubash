x='aba'
r=x
p='[aB]'
a=(ba aaa 'x y')
n=4
b=("${!r}" "${x#$p}" $((${#a[0]} * n)))
printf '%s\n' "${#b[@]}" "${b[@]}"
