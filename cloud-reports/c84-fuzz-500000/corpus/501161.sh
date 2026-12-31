x='Az ab'
p='[aB]'
a=('' 'a*' 'a:a')
n=3
cat <(cat <(printf '[%s]' ${v:-${x//$p/}} ${a[$((n * 2))%3]} d/a*))
