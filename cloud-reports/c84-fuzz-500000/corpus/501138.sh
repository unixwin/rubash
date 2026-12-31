shopt -s nocaseglob
g='z*'
a=(ba aaa 'x y')
x='a*b?'
s=$(printf '%s:' a$(cat <(printf '[%s]' d/$(printf %s "$g").* $(($(printf %s $(((${#a[1]} - ${#a[0]}) * 2))) + 1)))):$# "${x//?/X}")
printf '%s\n' "${s//a/_}"
