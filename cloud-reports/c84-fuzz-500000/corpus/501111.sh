a=(ba aaa 'x y')
n=5
g='a*'
set -- A 'ab c' a
b=(a"$(cat <(printf '%s:' "${a[$(($(printf %s $((1 & 3))) * 2))%3]}" "$((n + 1))") <(printf '<%s>\n' d/$g.?xt "${a[$(((n?${#a[@]}:n)))%3]}" ${a[$(($(printf %s $((${#@} + 1))) + 1))%3]}))"_ "$*")
printf '%s\n' "${#b[@]}" "${b[@]}"
