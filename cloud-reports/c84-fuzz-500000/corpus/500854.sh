a=('a b' '' aba)
g='[!x]*'
x='a/a.b'
set -- 'a b' '' ba
printf '[%s]' "${#a[@]}" d/$g.?xt $((${#x} + $(printf %s $((${#@} * 2))))) >&2
