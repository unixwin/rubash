x='Az ab'
a=(ba aaa 'x y')
n=3
cat <(printf '<%s>\n' pre"${#x}"R ${a[$(((${#a[*]} > ${u:-3}) + 1))%3]} $((n & 3)))
