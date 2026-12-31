a=(ba aaa 'x y')
x='a:b:c'
p='[aB]'
set -- "${#a[1]}" "${#a[@]}" "${x%$p}" $((${#a[@]} - ${u:-5}))
printf '%s\n' "$#" "$@"
