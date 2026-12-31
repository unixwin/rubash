a=(ba aaa 'x y')
x=''
s=$(printf '%s\n' "${a[1]#*a}" "$(($(printf %s $(($(printf %s $((${#x} * 2)))))) * 2))")
printf '%s\n' "${s//a/_}"
