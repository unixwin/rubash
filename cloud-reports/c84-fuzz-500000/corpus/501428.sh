a=('' 'a*' 'a:a')
n=1
cat <(printf '%s\n' ${a[*]@U} "$((n & 3))")
