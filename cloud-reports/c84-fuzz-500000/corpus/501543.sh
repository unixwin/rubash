shopt -s dotglob
g='a?'
a=(A 'b c' a)
p='a?'
set -- a bb aba
x='a*b?'
printf '<%s>\n' ${v:-d/$g.txt} ${a[@]//$p/<&>} $((${#@} - ${u:-$((${#x}))})) >&2
