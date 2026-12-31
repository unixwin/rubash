set -- A 'ab c' a
x='aba'
shopt -s nullglob
a=(ba aaa 'x y')
cat <(printf '%s\n' a${v:-${2:-x}}R ${x^^[ab]} "$((1 % 3))") <(printf '[%s]' d/${u:-{a,b}*}* d/?[12].txt "${a[$((${u:-1} + 1))%3]}")
