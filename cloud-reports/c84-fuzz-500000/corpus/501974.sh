n=3
a=('' 'a*' 'a:a')
s=$(printf '%s\n' "$(($((n & 3))))" "${#a[*]}")
printf '%s\n' "${s//a/_}"
