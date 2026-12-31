a=(A 'b c' a)
g='z*'
x='a b a'
b=(${a[*]/%[ab]/<&>} d/$g.* $((${#x} * $(printf %s $((1 * 2))))))
printf '%s\n' "${#b[@]}" "${b[@]}"
