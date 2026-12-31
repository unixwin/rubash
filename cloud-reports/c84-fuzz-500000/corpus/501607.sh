a=(ba aaa 'x y')
printf '%s\n' ${a[$((5 % 3))%3]} "${a[*]/#?/${n:-Z}}" d/?$(($(printf %s $((2 + 1))) % 2 + 1))
