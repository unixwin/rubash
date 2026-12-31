x='Az ab'
n=4
a=(ba aaa 'x y')
set -- 'a b' '' ba
shopt -s globstar
g='?'
b=(${x:-$(cat < <(printf '<%s>\n' "$(printf '<%s>\n' "$((($((n)) == (n & ${u:-1})) * 2))" "${a[@]/?/${n:-Z}}" "${@: -2}")" d/**/$(printf %s "$g").txt))} ${x//[ab]/X} "${a[1]: -1:$(($((n * 2)) % 3))}")
printf '%s\n' "${#b[@]}" "${b[@]}"
