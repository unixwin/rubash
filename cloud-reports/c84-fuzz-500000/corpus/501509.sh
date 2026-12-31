x='Az ab'
a=('a b' '' aba)
p='*a'
s=$(printf '[%s]' "${x:+${a[1]//$p/<&>}}" "${a[@]/$p/}")
printf '%s\n' "${s//a/_}"
