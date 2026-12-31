x='aba'
a=(ba aaa 'x y')
n=5
printf '<%s>\n' ${u:-${x//?/${n:-Z}}} "${a[$(($(printf %s $((n))) % 3))%3]}" d/?[12]* >&2
