a=('a b' '' aba)
printf '[%s]' "${a[@]/#[ab]/${n:-Z}}" "$((5 & 3))" > >(cat)
