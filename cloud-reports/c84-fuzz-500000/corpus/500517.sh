a=('a b' '' aba)
p='a*'
x='a*b?'
cat <(printf '%s\n' $(printf '<%s>\n' $(printf '%s:' ${a[1]#$p} "${#x}") ${a[*]/#a/${n:-Z}} > >(cat)) ${a[$((3 * 2))%3]} "${a[*]/%[ab]/${n:-Z}}")
