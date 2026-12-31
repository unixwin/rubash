set -- a bb aba
a=('a b' '' aba)
x='a  B'
printf '<%s>\n' $* ${a[@]%%a*} $((${#x} + (4 == 2)))
