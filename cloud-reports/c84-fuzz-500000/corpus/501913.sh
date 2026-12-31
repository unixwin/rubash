g='a*'
set -- '' 'a*' 'x y'
a=('a b' '' aba)
n=3
cat < <(printf '<%s>\n' d/*/$g* d/*/${u:-a*}.* ${#@} $((${#a[1]} * ${u:-$((n % 3))})))
