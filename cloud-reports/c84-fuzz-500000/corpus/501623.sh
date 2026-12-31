set -- a bb aba
a=(ba aaa 'x y')
p='?b*'
x='a*b?'
cat < <(printf '<%s>\n' "${@: -2}" d/*/{a,b}*.txt ${a[@]//$p/<&>} $((${#a[0]} * (2 != ${#x}))))
