g='*'
a=(ba aaa 'x y')
x='a b a'
n=4
shopt -s dotglob
p='?'
cat <(printf '%s:' "${u-d/*/$(printf %s "$g").?xt}" "${#a[0]}" "$(((${u:-5}?0:${#x}) % 3))") <(printf '%s:' $((((2 != n) | (${#a[*]} + 1)))) d/a*$(((${u:-5} == n) % 2 + 1)).?xt "${x/#$p/${n:-Z}}")
