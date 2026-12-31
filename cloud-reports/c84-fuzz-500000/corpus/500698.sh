a=(ba aaa 'x y')
cat <(printf '%s:' ${a[@]##a*} "$((4 * 2))")
