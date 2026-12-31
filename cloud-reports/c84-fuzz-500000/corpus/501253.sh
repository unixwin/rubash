set -- A 'ab c' a
shopt -s globstar
a=(A 'b c' a)
s=$(printf '%s:' ${v:-${2:-x}} d/**/${u:-[ab]?}.?xt $((${#a[*]} + 1)))
printf '%s\n' "${s//a/_}"
