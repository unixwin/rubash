shopt -s globstar
x='aba'
a=(ba aaa 'x y')
p='*a'
printf '[%s]' $(printf '<%s>\n' "$(printf '%s\n' d/**/${u:-?[12]}.?xt $((5 * 2)))" $((${#x}))) "${a[@]/%$p/X}"
