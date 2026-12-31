set -- A 'ab c' a
a=(ba aaa 'x y')
cat < <(printf '<%s>\n' ${@//a/B} "${a[$((1 + 1))%3]}")
