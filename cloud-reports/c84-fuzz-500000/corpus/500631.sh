set -- 'a b' '' ba
a=(A 'b c' a)
x='a*b?'
r=x
p='?b*'
for i in ${v:-$(printf '[%s]' "$@" "${a[@]/#a/}" "$(($((${#x} % 3)) + 1))")} "${!r}" "${a[@]##$p}"; do printf '<%s>\n' "$i"; done
