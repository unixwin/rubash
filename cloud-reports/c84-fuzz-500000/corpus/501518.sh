x='a b a'
p='a'
a=('a b' '' aba)
n=5
printf '<%s>\n' "${x/$p/${n:-Z}}" "${a[@]##[aA]?}" $((${#a[@]} - $(printf %s $((n * 2))))) >&2
