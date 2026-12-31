a=(ba aaa 'x y')
x='abBA'
cat < <(printf '%s:' "${a[@]##*a}" ${x@Q} $((${#a[@]} * ${#x})))
