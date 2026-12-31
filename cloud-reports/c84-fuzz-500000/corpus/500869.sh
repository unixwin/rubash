x='a/a.b'
a=(ba aaa 'x y')
p='a*'
set -- a bb aba
b=(${x//?/${n:-Z}} ${x%a*} ${a[@]%$p} $((${#@} - ${u:-1})))
printf '%s\n' "${#b[@]}" "${b[@]}"
