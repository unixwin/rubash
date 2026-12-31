n=4
a=(ba aaa 'x y')
set -- 'a b' '' ba
x='a/a.b'
p='[aB]'
printf '%s:' "$(printf '%s\n' "$(printf '<%s>\n' "$(printf '[%s]' d/a*$((1 % 2 + 1)).?xt $(($((n % 3)) % 3)) "${a[$(($(printf %s $((0 & 3)))))%3]}")" "${a[@]}" "${a[*]: -1:2}")" ${@//a/B})" "${x%%$p}" > >(cat)
