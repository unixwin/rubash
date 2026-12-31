set -- A 'ab c' a
a=(A 'b c' a)
x='abBA'
r=x
shopt -s dotglob
b=("${u:-$(cat <(printf '%s\n' ${#@} "${a[1]^a}" ${!r}))}" d/${u:-?[12]})
(( ${#b[@]} > $((((${u:-2} == 5)?${#x}:${#a[*]}) & 3)) ))
