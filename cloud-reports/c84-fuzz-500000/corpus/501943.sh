x='a*b?'
a=(ba aaa 'x y')
n=3
printf '<%s>\n' "${x: -1:1}" "${x/%a/${n:-Z}}" $((${#a[1]} + n)) > >(cat)
