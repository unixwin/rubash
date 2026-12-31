shopt -s nocaseglob
x='abBA'
a=('a b' '' aba)
printf '<%s>\n' d/* ${x@U} $((${#a[@]} * 3))
