a=('' 'a*' 'a:a')
x=''
r=x
s=$(printf '<%s>\n' "${#a[1]}" "${!r}" "${a[*]/#?/${n:-Z}}")
printf '%s\n' "${s//a/_}"
