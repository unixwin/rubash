g='[ab]?'
n=4
a=('' 'a*' 'a:a')
p='a?'
x='aba'
printf '[%s]' $(printf '%s:' "$(cat <(printf '%s:' d/$(printf %s "$g").txt d/a*$(($(printf %s $((n))) % 2 + 1)).?xt "${a[*]/%$p/${n:-Z}}"))" "${a[@]#*a}" ${x@Q}) d/$g*
