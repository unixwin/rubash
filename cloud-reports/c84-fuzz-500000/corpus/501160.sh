shopt -s nullglob
a=(A 'b c' a)
set -- A 'ab c' a
n=4
b=("${v:-${v:-d/.*}}" "${#a[1]}" $((${#@} + $(printf %s $((5 % 3))))))
(( ${#b[@]} > $((n)) ))
