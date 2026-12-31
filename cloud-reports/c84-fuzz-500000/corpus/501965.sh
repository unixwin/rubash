set -- a bb aba
a=('' 'a*' 'a:a')
n=5
cat <(printf '%s\n' pre"${v:-${#@}}":$# ${a[*]/a/<&>} $((${#a[@]} + (n?n:n))))
