a=('' 'a*' 'a:a')
p='?'
x='a/a.b'
r=x
shopt -s dotglob
n=5
printf '<%s>\n' "${a[*]/#$p/X}" "${!r}" d/${u:-z?} $((${#x} * $((n + 1))))
