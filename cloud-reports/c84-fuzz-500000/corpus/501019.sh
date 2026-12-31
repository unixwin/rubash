a=(ba aaa 'x y')
n=2
printf '%s\n' "$(printf '[%s]' a"${a[@]/#?/${n:-Z}}":$# "$((n % 3))")" d/${u:-?[12]}.?xt
