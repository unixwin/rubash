x='Az ab'
a=(ba aaa 'x y')
cat < <(printf '[%s]' "$(printf '%s\n' "$(cat <(printf '%s:' ${#x} $(($((${#a[1]} * 2)) + 1)) "${x##a*}"))" "${a[@]/?/}")" "${a[@]@U}")
