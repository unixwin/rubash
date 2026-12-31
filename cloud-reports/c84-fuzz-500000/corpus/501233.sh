x='a*b?'
set -- A 'ab c' a
a=(ba aaa 'x y')
printf '[%s]' $(printf '[%s]' ${#x} ${x/#?/$(((${#x}?${u:-4}:${#@}) & 3))} "${x,,}") "${a[@]%*a}"
