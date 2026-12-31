a=(ba aaa 'x y')
n=5
set -- 'a b' '' ba
x='Az ab'
shopt -s dotglob
cat <(printf '%s\n' ${a[1]:-$(cat < <(printf '<%s>\n' "$((($(printf %s $((3 * 2))) & n)))" "$@" "${x: $((${u:-1})):2}"))} d/*/a*$((${u:-2} % 2 + 1)).*)
