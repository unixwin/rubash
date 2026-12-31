shopt -s nocaseglob
a=(A 'b c' a)
p='a?'
set -- a bb aba
x='abBA'
cat < <(printf '<%s>\n' d/z?* "${a[1]/#$p/X}" $((${#@} - ${#x})))
