x='aba'
a=(ba aaa 'x y')
shopt -s dotglob
s=$(printf '%s\n' $((($(printf %s $((${#x} * 2))) != $((${#a[1]}))) & 3)) d/*/${u:-z?}.*)
printf '%s\n' "${s//a/_}"
