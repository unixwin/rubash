x='aba'
p='?'
set -- '' 'a*' 'x y'
a=(ba aaa 'x y')
cat < <(printf '[%s]' "${x//a/${n:-Z}}" "${x//$p/X}" "${@:1:2}" $((${#a[@]} - ${#a[*]})))
