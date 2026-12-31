set -- A 'ab c' a
a=('a b' '' aba)
n=5
printf '%s\n' $@ ${a[@]/?/<&>} $((${#@} * n))
