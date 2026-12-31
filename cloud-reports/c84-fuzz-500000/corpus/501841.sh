a=(ba aaa 'x y')
set -- A 'ab c' a
x=''
n=3
cat <(printf '[%s]' ${a[@]//?/<&>} ${@: -2} ${x,,} $((${#@} + (${#@}?n:${u:-2}))))
