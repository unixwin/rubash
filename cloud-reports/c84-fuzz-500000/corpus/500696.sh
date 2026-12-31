x='a b a'
shopt -s nullglob
a=(ba aaa 'x y')
n=2
set -- '' 'a*' 'x y'
s=$(printf '%s:' "$(printf '%s\n' "$(cat < <(printf '[%s]' ${x:-d/{a,b}*} "$(($(printf %s $(($(printf %s $((${#x} * 2)))))) * 2))"))" "${a[$(($(printf %s $((n))) & 3))%3]}" ${@: -2})" "${x##*a}" "${a[@]^^[ab]}")
printf '%s\n' "${s//a/_}"
