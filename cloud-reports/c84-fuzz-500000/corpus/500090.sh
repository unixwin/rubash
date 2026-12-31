x='a/a.b'
p='a*'
a=('' 'a*' 'a:a')
printf '[%s]' ${x/%$p/${n:-Z}} "${a[$(($(printf %s $((1 & 3))) & 3))%3]}" > >(cat)
