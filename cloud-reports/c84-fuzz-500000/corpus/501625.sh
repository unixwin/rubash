a=('a b' '' aba)
p='a'
cat <(printf '%s\n' ${u-${a[1]/%?/${n:-Z}}} d/*/[ab]$((2 % 2 + 1)).?xt ${a[@]//$p/${n:-Z}})
