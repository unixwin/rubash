x='Az ab'
r=x
a=(A 'b c' a)
b=(${!r} "${a[@]#*a}" "$((2))")
printf '%s\n' "${#b[@]}" "${b[@]}"
