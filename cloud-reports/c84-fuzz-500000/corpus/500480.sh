x='a*b?'
r=x
shopt -s nullglob
a=('' 'a*' 'a:a')
printf '[%s]' "${!r}" d/${u:-a' '*}.* d/${u:-*} $((${#a[0]} + ${#x}))
