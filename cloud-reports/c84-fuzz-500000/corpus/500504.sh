x=''
r=x
set -- '' 'a*' 'x y'
a=(ba aaa 'x y')
p='?b*'
n=2
cat < <(printf '[%s]' "${u-$(cat <(printf '<%s>\n' "${!r}" "$(($(printf %s $(((0?5:${#@}) & 3))) * 2))" "${a[@]/%$p/}"))}" "$((n + 1))")
