set -- A 'ab c' a
a=(ba aaa 'x y')
printf '%s\n' "${v:-${@//a/B}}" "$((${#a[*]} + 1))" > >(cat)
