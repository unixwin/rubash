a=(ba aaa 'x y')
x='a*b?'
n=2
set -- "${#a[0]}" "${x%[aA]?}" $((${#x} * (${u:-2} < n)))
printf '%s\n' "$#" "$@"
