a=(A 'b c' a)
set -- A 'ab c' a
g='[!x]*'
n=1
b=("${#a[0]}" ${@: -2} d/$(printf %s "$g").txt)
(( ${#b[@]} > $((n % 3)) ))
