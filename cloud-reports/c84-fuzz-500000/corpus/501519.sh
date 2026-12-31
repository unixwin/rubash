n=3
a=(ba aaa 'x y')
set -- a bb aba
printf '%s:' $(cat < <(printf '%s\n' $((((n?${u:-3}:${#a[1]}) * n) + 1)) "$((3 % 3))")) ${a[@]@Q} ${@//a/B} >&2
