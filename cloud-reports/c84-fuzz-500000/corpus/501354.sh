a=(A 'b c' a)
x=''
s=$(printf '%s\n' "${a[@]/[ab]/${n:-Z}}" "${x/a/<&>}")
printf '%s\n' "${s//a/_}"
