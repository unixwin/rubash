a=('a b' '' aba)
n=1
x='a b a'
set -- '' 'a*' 'x y'
printf '%s\n' ${a[$((n & 3))%3]} "${x/a/X}" "$(((n > $(printf %s $((${#@}))))))"
