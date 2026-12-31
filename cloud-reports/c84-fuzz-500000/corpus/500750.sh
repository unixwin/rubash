shopt -s globstar
g='z*'
a=('a b' '' aba)
b=("${v:-d/**/$(printf %s "$g").txt}" $(($(printf %s $(((${u:-3} | 5) * 2))))) "${a[*]##a*}")
(( ${#b[@]} > $(($((${#a[1]} + 1)) % 3)) ))
