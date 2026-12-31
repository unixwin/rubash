a=(ba aaa 'x y')
n=3
x='a  B'
r=x
cat < <(printf '[%s]' "$(cat < <(printf '%s:' $(printf '<%s>\n' ${a[@]//[ab]/} "$(($(printf %s $(((n + n) * 2))) & 3))" "${!r}") ${a[1]: -1:2} "$((((${#a[@]} > ${#x}) & n) % 3))"))" "$((((n?0:n)?n:n) % 3))")
