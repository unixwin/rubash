x='a  B'
a=('a b' '' aba)
shopt -s nullglob
cat <(printf '%s:' L"$(printf '<%s>\n' "$((${u:-$((${u:-$((0 * 2))} + 1))} & 3))" ${x: -1:1} "${a[1]%%*a}")":$# d/*/[!b]** d/a*$(($((${#x} * 2)) % 2 + 1)).*)
