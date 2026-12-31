n=5
g='z*'
a=(ba aaa 'x y')
set -- a bb aba
shopt -s globstar
x='aba'
r=x
b=("$(printf '<%s>\n' $(printf '<%s>\n' "$((n + 1))" d/$g d/${u:-a*}.*) "${a[@]: 1:2}" $(($(($(printf %s $((${#@}))) & 3)) + 1)))" d/**/$(printf %s "$g")* "${!r}")
(( ${#b[@]} > $((n & 3)) ))
