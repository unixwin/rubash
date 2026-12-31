a=(ba aaa 'x y')
set -- '' 'a*' 'x y'
cat <(cat <(printf '[%s]' ${a[@]} $((${u:-2} % 3)) "$*"))
