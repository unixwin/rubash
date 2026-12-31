x='a b a'
p='?b*'
a=(ba aaa 'x y')
n=5
set -- "${x%%$p}" "${#a[0]}" $((${#a[0]} * (n != n)))
printf '%s\n' "$#" "$@"
