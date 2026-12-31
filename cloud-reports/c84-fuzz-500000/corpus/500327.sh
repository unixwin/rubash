set -- a bb aba
a=(ba aaa 'x y')
x='abBA'
printf '[%s]' "${@: -2}" $((($((${#a[1]}))?${#x}:1) + 1)) d/${u:-.*}*
