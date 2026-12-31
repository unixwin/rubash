x='a*b?'
a=(ba aaa 'x y')
set -- "${v:-L"${x/[ab]/}":$#}" d/${u:-*}.?xt $((${#a[1]} + ${#x}))
printf '%s\n' "$#" "$@"
