x='abBA'
a=(ba aaa 'x y')
n=2
cat <(printf '[%s]' ${x:+$(cat <(cat <(printf '[%s]' L"${a[1]//?/}"_ ${a[@]#*a})))} $((($(printf %s $((${u:-1} + 1)))?${#a[*]}:${#x}) * 2)) ${a[$(($((n % 3)) * 2))%3]})
