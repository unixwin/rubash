a=('a b' '' aba)
p='*a'
x='a*b?'
printf '%s:' pre"${a[@]/%$p/X}":$# ${a[@]#*a} $((${#x} + ${u:-3})) > >(cat)
