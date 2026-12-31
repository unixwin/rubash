x='aba'
a=(A 'b c' a)
s=$(printf '<%s>\n' pre${x@Q}R "${a[1]//a/}")
printf '%s\n' "${s//a/_}"
