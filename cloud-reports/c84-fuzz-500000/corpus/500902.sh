shopt -s dotglob
g='a?'
x='a/a.b'
p='a?'
a=(A 'b c' a)
n=1
printf '%s:' d/$g.?xt "${x%$p}" ${a[@]: 1:2} $((${#x} + $(printf %s $((n))))) >&2
